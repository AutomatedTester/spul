// The private parts of XCTest that a host agent would use, called by name so
// that a missing one is an answer and not a crash.
#import "Input.h"
#import <UIKit/UIKit.h>
#import <arpa/inet.h>
#import <objc/message.h>
#import <objc/runtime.h>
#import <poll.h>
#import <sys/socket.h>
#import <unistd.h>

static int server = -1, app = -1;
static NSMutableData *unread;

int spul_listen(void) {
  if (app >= 0) close(app);
  if (server >= 0) close(server);
  app = -1;
  unread = [NSMutableData data];
  server = socket(AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in at = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
  socklen_t size = sizeof at;
  if (bind(server, (struct sockaddr *)&at, size) || listen(server, 1) || getsockname(server, (struct sockaddr *)&at, &size)) return -1;
  return ntohs(at.sin_port);
}
bool spul_accept(double seconds) {
  struct pollfd p = {.fd = server, .events = POLLIN};
  if (poll(&p, 1, (int)(seconds * 1000)) != 1) return false;
  app = accept(server, NULL, NULL);
  return app >= 0;
}
NSString *spul_ask(NSString *line) {
  NSData *d = [[line stringByAppendingString:@"\n"] dataUsingEncoding:NSUTF8StringEncoding];
  if (write(app, d.bytes, d.length) != (ssize_t)d.length) return nil;
  for (;;) {
    NSRange end = [unread rangeOfData:[NSData dataWithBytes:"\n" length:1] options:0 range:NSMakeRange(0, unread.length)];
    if (end.location != NSNotFound) {
      NSString *reply = [[NSString alloc] initWithData:[unread subdataWithRange:NSMakeRange(0, end.location)] encoding:NSUTF8StringEncoding];
      [unread replaceBytesInRange:NSMakeRange(0, end.location + 1) withBytes:NULL length:0];
      return reply;
    }
    struct pollfd p = {.fd = app, .events = POLLIN};
    char more[4096];
    if (poll(&p, 1, 30000) != 1) return nil;
    ssize_t n = read(app, more, sizeof more);
    if (n <= 0) return nil;
    [unread appendBytes:more length:(NSUInteger)n];
  }
}

static bool waits = true;
NSArray<NSString *> *spul_waits(bool wanted) {
  waits = wanted;
  static NSMutableArray *found;
  if (found) return found;
  found = [NSMutableArray array];
  for (NSString *name in @[@"XCUIApplicationProcess", @"XCUIApplication", @"XCUIApplicationImpl"]) {
    Class c = NSClassFromString(name);
    unsigned count = 0;
    Method *all = class_copyMethodList(c, &count);
    for (unsigned i = 0; i < count; i++) {
      SEL s = method_getName(all[i]);
      NSString *what = NSStringFromSelector(s);
      if ([what rangeOfString:@"uiescence"].location == NSNotFound) continue;
      const char *type = method_getTypeEncoding(all[i]);
      NSString *said = [NSString stringWithFormat:@"%@ %@ %s", name, what, type];
      // Only those that wait, and take nothing but yes or no.
      unsigned args = method_getNumberOfArguments(all[i]);
      bool plain = [what hasPrefix:@"waitForQuiescence"] && args <= 4 && (type[0] == 'v' || type[0] == 'B' || type[0] == 'c');
      for (unsigned a = 2; a < args; a++) {
        char t[8];
        method_getArgumentType(all[i], a, t, sizeof t);
        plain &= t[0] == 'B' || t[0] == 'c';
      }
      if (plain) {
        IMP old = method_getImplementation(all[i]);
        method_setImplementation(all[i], imp_implementationWithBlock(^BOOL(id me, BOOL x, BOOL y) {
          return waits ? ((BOOL(*)(id, SEL, BOOL, BOOL))old)(me, s, x, y) : YES; }));
        said = [said stringByAppendingString:@" (changed)"];
      }
      [found addObject:said];
    }
    free(all);
  }
  return found;
}

static void synthesize(NSArray *paths, NSString *name, void (^done)(NSString *)) {
  id record = [NSClassFromString(@"XCSynthesizedEventRecord") alloc];
  SEL make = NSSelectorFromString(@"initWithName:interfaceOrientation:"), add = NSSelectorFromString(@"addPointerEventPath:"),
      send = NSSelectorFromString(@"synthesizeEvent:completion:"), get = NSSelectorFromString(@"eventSynthesizer");
  id device = ((id(*)(id, SEL))objc_msgSend)(NSClassFromString(@"XCUIDevice"), NSSelectorFromString(@"sharedDevice"));
  if (![record respondsToSelector:make] || ![device respondsToSelector:get]) return done(@"no XCSynthesizedEventRecord or eventSynthesizer");
  record = ((id(*)(id, SEL, id, NSInteger))objc_msgSend)(record, make, name, UIInterfaceOrientationPortrait);
  id synthesizer = ((id(*)(id, SEL))objc_msgSend)(device, get);
  if (![record respondsToSelector:add] || ![synthesizer respondsToSelector:send]) return done(@"no addPointerEventPath: or synthesizeEvent:completion:");
  for (id path in paths) ((void (*)(id, SEL, id))objc_msgSend)(record, add, path);
  ((void (*)(id, SEL, id, id))objc_msgSend)(synthesizer, send, record, ^(BOOL ok, NSError *e) { done(ok ? nil : e.description ?: @"refused"); });
}
void spul_touch(NSArray<NSArray<NSNumber *> *> *steps, void (^done)(NSString *)) {
  @try {
    id path = nil;
    NSMutableArray *paths = [NSMutableArray array];
    for (NSArray<NSNumber *> *s in steps) {
      CGPoint at = CGPointMake(s[1].doubleValue, s[2].doubleValue);
      double when = s[3].doubleValue;
      if (!path || s[0].intValue == 0) {  // each touch has a path of its own
        path = [NSClassFromString(@"XCPointerEventPath") alloc];
        path = ((id(*)(id, SEL, CGPoint, double))objc_msgSend)(path, NSSelectorFromString(@"initForTouchAtPoint:offset:"), at, when);
        if (path) [paths addObject:path];
      } else if (s[0].intValue == 1) {
        ((void (*)(id, SEL, CGPoint, double))objc_msgSend)(path, NSSelectorFromString(@"moveToPoint:atOffset:"), at, when);
      } else {
        ((void (*)(id, SEL, double))objc_msgSend)(path, NSSelectorFromString(@"liftUpAtOffset:"), when);
      }
    }
    if (!path) return done(@"no XCPointerEventPath");
    synthesize(paths, @"touch", done);
  } @catch (NSException *e) { done(e.description); }
}
void spul_type(NSString *text, void (^done)(NSString *)) {
  @try {
    id path = [NSClassFromString(@"XCPointerEventPath") alloc];
    path = ((id(*)(id, SEL))objc_msgSend)(path, NSSelectorFromString(@"initForTextInput"));
    ((void (*)(id, SEL, id, double, unsigned long, BOOL))objc_msgSend)(path, NSSelectorFromString(@"typeText:atOffset:typingSpeed:shouldRedact:"), text, 0, 60, NO);
    synthesize(@[path], @"type", done);
  } @catch (NSException *e) { done(e.description); }
}
