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
// Only where the class has a version of its own: the one it inherits is swapped
// already.
static void swap_own(Class c, SEL s, id (^with)(IMP old)) {
  unsigned count = 0;
  Method *all = class_copyMethodList(c, &count);
  for (unsigned i = 0; i < count; i++)
    if (method_getName(all[i]) == s) swap(c, s, with);
  free(all);
}
static void catch_makers(Class c, bool of_class) {
  unsigned count = 0;
  Method *all = class_copyMethodList(c, &count);
  for (unsigned i = 0; i < count; i++) {
    SEL s = method_getName(all[i]);
    const char *name = sel_getName(s);
    unsigned given = method_getNumberOfArguments(all[i]) - 2;
    char kind[8] = "";
    method_getReturnType(all[i], kind, sizeof kind);
    if (!strcasestr(name, "displayLink") || !strstr(name, "arget:selector:") || !strncmp(name, "init", 4) || kind[0] != '@') continue;
    bool known = !strcmp(name, "displayLinkWithTarget:selector:") && (c == object_getClass(CADisplayLink.class) || c == UIScreen.class);
    known |= !strcmp(name, "displayLinkWithDisplay:target:selector:") && c == object_getClass(CADisplayLink.class);
    bool objects = given == 2 || given == 3;
    for (unsigned a = 2; a < given + 1 && objects; a++) {
      char type[8] = "";
      method_getArgumentType(all[i], a, type, sizeof type);
      objects = type[0] == '@';
    }
    fprintf(stderr, "LINKS %c[%s %s] %s\n", of_class ? '+' : '-', class_getName(c), name, known ? "known" : objects ? "caught" : "NOT caught");
    if (known || !objects) continue;
    IMP old = method_getImplementation(all[i]);
    if (given == 2)
      method_setImplementation(all[i], imp_implementationWithBlock(^id(id me, id target, SEL then) {
        id (*call)(id, SEL, id, SEL) = (id(*)(id, SEL, id, SEL))old;
        if (!on || [target isKindOfClass:SpulLink.class] || !ours(target)) return call(me, s, target, then);
        SpulLink *l = [SpulLink new];
        l.target = target; l.selector = then;
        id made = call(me, s, l, @selector(real:));
        return made ? make_link(made, l) : nil; }));
    else
      method_setImplementation(all[i], imp_implementationWithBlock(^id(id me, id first, id target, SEL then) {
        id (*call)(id, SEL, id, id, SEL) = (id(*)(id, SEL, id, id, SEL))old;
        if (!on || [target isKindOfClass:SpulLink.class] || !ours(target)) return call(me, s, first, target, then);
        SpulLink *l = [SpulLink new];
        l.target = target; l.selector = then;
        id made = call(me, s, first, l, @selector(real:));
        return made ? make_link(made, l) : nil; }));
  }
  free(all);
}
static void screen_starts(void) {
  links = [NSMutableArray array];
  for (Class c in @[CADisplayLink.class, object_getClass(CADisplayLink.class)]) {
    unsigned count = 0;
    Method *all = class_copyMethodList(c, &count);
    for (unsigned i = 0; i < count; i++) fprintf(stderr, "DISPLAYLINK %s %s\n", class_isMetaClass(c) ? "+" : "-", sel_getName(method_getName(all[i])));
    free(all);
  }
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
  // iOS 27 has more ways to make one than those. Whatever takes a target and a
  // selector last makes a link of ours; what comes before them is passed on.
  for (Class of in @[CADisplayLink.class, UIView.class, NSClassFromString(@"SwiftUI.ViewGraphDisplayLink") ?: UIView.class]) {
    unsigned count = 0;
    const char *image = class_getImageName(of);
    const char **names = image ? objc_copyClassNamesForImage(image, &count) : NULL;
    for (unsigned i = 0; i < count; i++) {
      Class one = objc_getClass(names[i]);
      if (one) { catch_makers(one, false); catch_makers(object_getClass(one), true); }
    }
    free(names);
  }
#define OURS(link) ((SpulLink *)objc_getAssociatedObject(link, LINK))
  // iOS 27 gives SwiftUI a link of a class of its own, which keeps another inside
  // it and has its own version of these methods. The one inside only calls it.
  static bool inside;
  for (Class kind in @[CADisplayLink.class, NSClassFromString(@"_CASystemDisplayLink") ?: CADisplayLink.class]) {
    swap_own(kind, @selector(addToRunLoop:forMode:), ^id(IMP old) { return ^(id c, id loop, id mode) {
      if (on && !OURS(c) && !inside) {  // one that no way above has caught: say so
        tally(escaped, @"a display link not made through a known way", PC);
        fprintf(stderr, "TRACE a link that is not held: %s\n%s\n", [c description].UTF8String, [[NSThread callStackSymbols] componentsJoinedByString:@"\n"].UTF8String);
      }
      OURS(c).added = true;
      bool was = inside;
      inside |= OURS(c) != nil;
      ((void(*)(id, SEL, id, id))old)(c, @selector(addToRunLoop:forMode:), loop, mode);
      inside = was; }; });
    swap_own(kind, @selector(invalidate), ^id(IMP old) { return ^(id c) {
      OURS(c).ended = true; ((void(*)(id, SEL))old)(c, @selector(invalidate)); }; });
    swap_own(kind, @selector(timestamp), ^id(IMP old) { return ^CFTimeInterval(id c) {
      return OURS(c) ? nanos(abs0 + ticks(frame_at)) / 1e9 : ((CFTimeInterval(*)(id, SEL))old)(c, @selector(timestamp)); }; });
    swap_own(kind, @selector(targetTimestamp), ^id(IMP old) { return ^CFTimeInterval(id c) {
      return OURS(c) ? nanos(abs0 + ticks(frame_at + FRAME)) / 1e9 : ((CFTimeInterval(*)(id, SEL))old)(c, @selector(targetTimestamp)); }; });
    if (kind == NSClassFromString(@"_CASystemDisplayLink")) {
      unsigned count = 0;
      Method *all = class_copyMethodList(kind, &count);
      for (unsigned i = 0; i < count; i++) fprintf(stderr, "SYSTEMLINK - %s\n", sel_getName(method_getName(all[i])));
      free(all);
    } else if (!NSClassFromString(@"_CASystemDisplayLink")) break;
  }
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
