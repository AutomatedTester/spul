// The clock's hold on what is drawn; part of clock.m.
//
// Display links run once for each virtual 60th of a second. Core Animation
// draws in another process, on real time, so each window's layer is all but
// stopped at our time: what is under it is drawn as of then. At a speed of 0 no
// animation would ever end, and nobody would be told that one had.

#define CRAWL 1e-10

#define FRAME (NSEC_PER_SEC / 60)

@interface SpulLink : NSObject
@property(strong) id target;
@property SEL selector;
@property(weak) CADisplayLink *link;
@property bool ended, added;
@end
@implementation SpulLink
- (void)real:(CADisplayLink *)link {}  // the screen's own frames are not ours
@end
static NSMutableArray<SpulLink *> *links;  // the main thread's
static const void *LINK = &LINK;
static uint64_t frame_at;

static uint64_t next_frame(void) {
  __block bool any = false;
  dispatch_sync(dispatch_get_main_queue(), ^{
    for (SpulLink *l in links) any |= l.added && !l.ended && l.link && !l.link.paused;
  });
  return any ? (moved / FRAME + 1) * FRAME : UINT64_MAX;
}
static void draw_frame(void) {
  frame_at = moved;
  for (SpulLink *l in [links copy]) {
    CADisplayLink *link = l.link;
    if (!l.added || l.ended || !link || link.paused) continue;
    ((void (*)(id, SEL, id))objc_msgSend)(l.target, l.selector, link);
  }
  [CATransaction flush];
}

static void stop_layer(UIWindow *w) {
  w.layer.speed = CRAWL;
  w.layer.timeOffset = nanos(v_abs()) / 1e9;
}
static void screen_moved(void) {
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  for (UIScene *scene in UIApplication.sharedApplication.connectedScenes)
    if ([scene isKindOfClass:UIWindowScene.class])
      for (UIWindow *w in ((UIWindowScene *)scene).windows) stop_layer(w);
  [CATransaction commit];
  [CATransaction flush];
}

static id make_link(id made, SpulLink *l) {
  l.link = made;
  objc_setAssociatedObject(made, LINK, l, OBJC_ASSOCIATION_RETAIN);
  [links filterUsingPredicate:[NSPredicate predicateWithBlock:^BOOL(SpulLink *o, id b) { return o.link && !o.ended; }]];
  [links addObject:l];
  return made;
}
static bool ours(id target) {
  const char *from = class_getImageName(object_getClass(target));
  NSString *image = from ? @(from).lastPathComponent : @"?";
  // The link that fetches touches stays real.
  bool real = [NSStringFromClass(object_getClass(target)) isEqual:@"UIEventFetcher"] || [image isEqual:@"QuartzCore"];
  tally(real ? escaped : held_for, [@"display link of " stringByAppendingString:NSStringFromClass(object_getClass(target))], (__bridge void *)object_getClass(target));
  return !real;
}
static void screen_starts(void) {
  links = [NSMutableArray array];
  SEL make = @selector(displayLinkWithTarget:selector:);
  id (^caught)(IMP) = ^id(IMP old) {
    return ^(id c, id target, SEL s) {
      id (*call)(id, SEL, id, SEL) = (id(*)(id, SEL, id, SEL))old;
      if ([target isKindOfClass:SpulLink.class] || !ours(target)) return call(c, make, target, s);
      SpulLink *l = [SpulLink new];
      l.target = target;
      l.selector = s;
      return make_link(call(c, make, l, @selector(real:)), l);
    }; };
  swap(object_getClass(CADisplayLink.class), make, caught);
  // SwiftUI on iOS asks for a display by name. The two above may end up here
  // too, with a target that is already ours.
  SEL on_display = NSSelectorFromString(@"displayLinkWithDisplay:target:selector:");
  swap(object_getClass(CADisplayLink.class), on_display, ^id(IMP old) {
    return ^(id c, id display, id target, SEL s) {
      id (*call)(id, SEL, id, id, SEL) = (id(*)(id, SEL, id, id, SEL))old;
      if ([target isKindOfClass:SpulLink.class] || !ours(target)) return call(c, on_display, display, target, s);
      SpulLink *l = [SpulLink new];
      l.target = target;
      l.selector = s;
      return make_link(call(c, on_display, display, l, @selector(real:)), l);
    }; });
  swap(UIScreen.class, make, caught);
#define OURS(link) ((SpulLink *)objc_getAssociatedObject(link, LINK))
  swap(CADisplayLink.class, @selector(addToRunLoop:forMode:), ^id(IMP old) { return ^(id c, id loop, id mode) {
    OURS(c).added = true; ((void(*)(id, SEL, id, id))old)(c, @selector(addToRunLoop:forMode:), loop, mode); }; });
  swap(CADisplayLink.class, @selector(invalidate), ^id(IMP old) { return ^(id c) {
    OURS(c).ended = true; ((void(*)(id, SEL))old)(c, @selector(invalidate)); }; });
  swap(CADisplayLink.class, @selector(timestamp), ^id(IMP old) { return ^CFTimeInterval(id c) {
    return OURS(c) ? nanos(abs0 + ticks(frame_at)) / 1e9 : ((CFTimeInterval(*)(id, SEL))old)(c, @selector(timestamp)); }; });
  swap(CADisplayLink.class, @selector(targetTimestamp), ^id(IMP old) { return ^CFTimeInterval(id c) {
    return OURS(c) ? nanos(abs0 + ticks(frame_at + FRAME)) / 1e9 : ((CFTimeInterval(*)(id, SEL))old)(c, @selector(targetTimestamp)); }; });
  // The clock has to stop where each animation ends, for its end to be told then.
  // UIKit gives a delay as a start relative to now. Core Animation would add it
  // in real time, which crawls here, so it is made absolute.
  swap(CALayer.class, @selector(addAnimation:forKey:), ^id(IMP old) { return ^(CALayer *c, CAAnimation *a, NSString *key) {
    if (on && a.beginTime > 0 && [a respondsToSelector:NSSelectorFromString(@"beginTimeMode")] &&
        [[a valueForKey:@"beginTimeMode"] isEqual:@"relative"]) {
      a = [a copy];
      a.beginTime += nanos(v_abs()) / 1e9;
      [a setValue:@"absolute" forKey:@"beginTimeMode"];
    }
    ((void(*)(id, SEL, id, id))old)(c, @selector(addAnimation:forKey:), a, key);
    double from = nanos(v_abs()) / 1e9, lasts = a.duration ?: CATransaction.animationDuration;
    lasts *= (a.repeatCount ?: 1) * (a.autoreverses ? 2 : 1);
    if (a.repeatDuration) lasts = a.repeatDuration;
    double wait = (a.beginTime > from ? a.beginTime - from : 0) + lasts / (a.speed > 0 ? a.speed : 1);
    if (on && wait < 1e6) hold(moved + (uint64_t)(wait * 1e9) + 1000, 0, nil, ^{});
  }; });
  // The app's media time is what a window's layer has, so between the two there
  // is nothing to convert. Core Animation would convert by the real time.
#define CONVERT(name)                                                                                    \
  swap(CALayer.class, @selector(convertTime:name:), ^id(IMP old) { return ^CFTimeInterval(CALayer *c, CFTimeInterval t, CALayer *other) { \
    CALayer *top = c;                                                                                    \
    while (!other && top.superlayer) top = top.superlayer;                                               \
    if (!other && top.speed == (float)CRAWL) other = top;                                                \
    return ((CFTimeInterval(*)(id, SEL, CFTimeInterval, id))old)(c, @selector(convertTime:name:), t, other); }; });
  CONVERT(fromLayer)
  CONVERT(toLayer)
  [NSNotificationCenter.defaultCenter addObserverForName:UIWindowDidBecomeVisibleNotification object:nil queue:nil
                                              usingBlock:^(NSNotification *n) { stop_layer(n.object); }];
}
