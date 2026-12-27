// The stand-in for a probe: says from inside the app that it is there.
#import <UIKit/UIKit.h>
#import <arpa/inet.h>
#import <sys/socket.h>
#import <unistd.h>

static void report(NSDictionary *what) {
  NSDictionary *env = NSProcessInfo.processInfo.environment;
  NSMutableDictionary *all = [what mutableCopy];
  all[@"token"] = env[@"SPUL_TOKEN"] ?: @"";
  all[@"bundle"] = NSBundle.mainBundle.bundleIdentifier ?: @"";
  all[@"ios"] = NSProcessInfo.processInfo.operatingSystemVersionString;
  NSMutableData *line = [[NSJSONSerialization dataWithJSONObject:all options:0 error:nil] mutableCopy];
  [line appendBytes:"\n" length:1];

  struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons((uint16_t)[env[@"SPUL_PORT"] intValue])};
  to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  int s = socket(AF_INET, SOCK_STREAM, 0);
  if (connect(s, (struct sockaddr *)&to, sizeof to) == 0) {
    write(s, line.bytes, line.length);
  } else {
    NSLog(@"spul probe: cannot connect: %s", strerror(errno));
  }
  close(s);
}

static NSUInteger count(UIView *view) {
  NSUInteger n = 1;
  for (UIView *child in view.subviews) n += count(child);
  return n;
}

static void on_screen(void) {
  NSMutableArray *windows = [NSMutableArray array];
  for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
    if (![scene isKindOfClass:UIWindowScene.class]) continue;
    for (UIWindow *window in ((UIWindowScene *)scene).windows) {
      [windows addObject:@{
        @"root" : NSStringFromClass(window.rootViewController.class) ?: @"none",
        @"views" : @(count(window)),
      }];
    }
  }
  report(@{@"event" : @"on_screen", @"windows" : windows});
}

__attribute__((constructor)) static void loaded(void) {
  @autoreleasepool {
    report(@{@"event" : @"loaded", @"app_exists" : @(UIApplication.sharedApplication != nil)});
    __block id once = [NSNotificationCenter.defaultCenter
        addObserverForName:UIApplicationDidBecomeActiveNotification
                    object:nil
                     queue:NSOperationQueue.mainQueue
                usingBlock:^(NSNotification *n) {
                  [NSNotificationCenter.defaultCenter removeObserver:once];
                  dispatch_async(dispatch_get_main_queue(), ^{ on_screen(); });
                }];
  }
}
