// The stand-in for a probe that reads the accessibility tree inside the app.
// It answers one line with one line of JSON:
//   public    the tree by UIKit's public accessibility API
//   snapshot  the tree by the private method that makes a snapshot for tests
#import <UIKit/UIKit.h>
#import <arpa/inet.h>
#import <dlfcn.h>
#import <objc/message.h>
#import <pthread.h>
#import <sys/socket.h>
#import <unistd.h>

// Nobody builds a tree until accessibility or automation is on. The switch
// itself belongs to the whole machine, so it is left alone, and only this
// app's question is answered.
extern int _AXSAutomationEnabled(void), _AXSApplicationAccessibilityEnabled(void);
static bool on;
static int automation(void) { return on ? 1 : _AXSAutomationEnabled(); }
static int accessibility(void) { return on ? 1 : _AXSApplicationAccessibilityEnabled(); }
#define INTERPOSE(ours, theirs)                                                    \
  __attribute__((used, section("__DATA,__interpose"))) static struct {             \
    const void *a, *b;                                                             \
  } interpose_##theirs = {(const void *)(unsigned long)&ours,                      \
                          (const void *)(unsigned long)&theirs};
INTERPOSE(automation, _AXSAutomationEnabled)
INTERPOSE(accessibility, _AXSApplicationAccessibilityEnabled)

static id value(id v) {
  if (!v) return NSNull.null;
  if ([v isKindOfClass:NSAttributedString.class]) return [v string];
  return [v isKindOfClass:NSString.class] || [v isKindOfClass:NSNumber.class] ? v : [v description];
}
static NSArray *box(CGRect r) { return @[@(r.origin.x), @(r.origin.y), @(r.size.width), @(r.size.height)]; }
static CGRect real_rect(CGRect r) { return CGRectIsNull(r) || CGRectIsInfinite(r) ? CGRectZero : r; }

static NSArray *children(id e) {
  if ([e isAccessibilityElement]) return @[];
  NSArray *own = [e automationElements] ?: [e accessibilityElements];
  if (own) return own;
  NSInteger n = [e accessibilityElementCount];
  if (n > 0 && n != NSNotFound) {
    NSMutableArray *all = [NSMutableArray array];
    for (NSInteger i = 0; i < n; i++) if ([e accessibilityElementAtIndex:i]) [all addObject:[e accessibilityElementAtIndex:i]];
    return all;
  }
  if (![e isKindOfClass:UIView.class]) return @[];
  NSMutableArray *seen = [NSMutableArray array];
  for (UIView *v in [e subviews]) if (!v.hidden && v.alpha > 0 && !v.accessibilityElementsHidden) [seen addObject:v];
  return seen;
}
static NSDictionary *node(id e, int depth) {
  NSMutableArray *under = [NSMutableArray array];
  if (depth < 60) for (id c in children(e)) [under addObject:node(c, depth + 1)];
  id identifier = [e respondsToSelector:@selector(accessibilityIdentifier)] ? [e accessibilityIdentifier] : nil;
  return @{@"class" : NSStringFromClass([e class]), @"element" : @([e isAccessibilityElement]),
           @"traits" : @([e accessibilityTraits]), @"label" : value([e accessibilityLabel]), @"value" : value([e accessibilityValue]),
           @"identifier" : value(identifier), @"frame" : box(real_rect([e accessibilityFrame])), @"children" : under,
           @"field" : @([e isKindOfClass:UITextField.class]),
           @"placeholder" : [e isKindOfClass:UITextField.class] ? value([e placeholder]) : NSNull.null};
}

// Apple's snapshot as JSON: its attributes keep their numbers as names.
static id plain(NSDictionary *s) {
  if (!s) return NSNull.null;
  NSMutableDictionary *attributes = [NSMutableDictionary dictionary];
  NSDictionary *from = s[@"UIAccessibilitySnapshotKeyAttributes"];
  for (id k in from) attributes[[k description]] = value(from[k]);
  NSMutableArray *under = [NSMutableArray array];
  for (id c in s[@"UIAccessibilitySnapshotKeyChildren"]) [under addObject:plain(c)];
  return @{@"attributes" : attributes, @"children" : under};
}

static id answer(NSString *what) {
  if ([what isEqual:@"snapshot"])
    return plain(((id(*)(id, SEL))objc_msgSend)(UIApplication.sharedApplication, NSSelectorFromString(@"_accessibilityUserTestingSnapshot")));
  NSMutableArray *windows = [NSMutableArray array];
  for (UIScene *scene in UIApplication.sharedApplication.connectedScenes)
    if ([scene isKindOfClass:UIWindowScene.class])
      for (UIWindow *w in ((UIWindowScene *)scene).windows) if (!w.hidden) [windows addObject:node(w, 0)];
  return @{@"class" : @"windows", @"children" : windows};
}

static void *serve(void *unused) {
  struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons((uint16_t)atoi(getenv("SPUL_PORT")))};
  to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  int s = socket(AF_INET, SOCK_STREAM, 0);
  if (connect(s, (struct sockaddr *)&to, sizeof to)) { NSLog(@"spul probe: cannot connect"); return NULL; }
  FILE *in = fdopen(s, "r+");
  setvbuf(in, NULL, _IONBF, 0);
  char line[64];
  while (fgets(line, sizeof line, in)) @autoreleasepool {
    NSString *what = [@(line) stringByTrimmingCharactersInSet:NSCharacterSet.newlineCharacterSet];
    __block NSDictionary *reply;
    dispatch_sync(dispatch_get_main_queue(), ^{
      CFTimeInterval from = CACurrentMediaTime();
      @try { id tree = answer(what); reply = @{@"tree" : tree, @"ms" : @((CACurrentMediaTime() - from) * 1000)}; }
      @catch (NSException *e) { reply = @{@"error" : e.description}; }
    });
    NSMutableData *d = [[NSJSONSerialization dataWithJSONObject:reply options:0 error:nil] mutableCopy];
    [d appendBytes:"\n" length:1];
    for (size_t at = 0; at < d.length;) {
      ssize_t n = write(s, (const char *)d.bytes + at, d.length - at);
      if (n <= 0) return NULL;
      at += (size_t)n;
    }
  }
  NSLog(@"spul probe: the Mac is gone: %s", strerror(errno));
  return NULL;
}

__attribute__((constructor)) static void start(void) {
  if (!getenv("SPUL_PORT")) return;
  on = getenv("SPUL_AX") != NULL;
  // A file opened earlier than this can be closed under us as the app starts.
  [NSNotificationCenter.defaultCenter addObserverForName:UIApplicationDidFinishLaunchingNotification object:nil queue:nil
                                              usingBlock:^(NSNotification *n) {
    pthread_t t;
    pthread_create(&t, NULL, serve, NULL);
  }];
}
