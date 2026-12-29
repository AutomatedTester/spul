// The stand-in for a probe: sends what the app asks for to its own world.
//
// SPUL_WORLD is the port of its world on this machine, a proxy that answers
// CONNECT. SPUL_ROUTE says how much is routed:
//   context: the process's default network context alone, one public call
//   all:     also each URL session and each web view, and what the app does
//            with sockets of its own, and each datagram, is refused and named.
// SPUL_NO_PROXY leaves the default context alone: with it a Mac, where the
// proxy refuses datagrams, shows that this library does too.
#import <CFNetwork/CFNetwork.h>
#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <Network/NSURLSession+Network.h>
#import <WebKit/WebKit.h>
#import <arpa/inet.h>
#import <dlfcn.h>
#import <mach-o/dyld.h>
#import <netdb.h>
#import <objc/runtime.h>
#import <sys/socket.h>

static nw_proxy_config_t proxy;
static NSDictionary *by_name;  // The same proxy, as older calls take it.
static BOOL whole;
static char bundle[4096];

static void refused(NSString *what) {
  const char *to = getenv("SPUL_REFUSED");
  FILE *f = to ? fopen(to, "a") : NULL;
  if (f) { fprintf(f, "%s\n", what.UTF8String); fclose(f); }
}

// Whether the code at `caller` came with the app.
static BOOL of_app(void *caller) {
  Dl_info i;
  return whole && dladdr(caller, &i) && i.dli_fname && strncmp(i.dli_fname, bundle, strlen(bundle)) == 0;
}

static int my_getaddrinfo(const char *host, const char *port, const struct addrinfo *want, struct addrinfo **found) {
  if (host && of_app(__builtin_return_address(0))) {
    refused([NSString stringWithFormat:@"getaddrinfo %s", host]);
    return EAI_NONAME;
  }
  return getaddrinfo(host, port, want, found);
}

// Whether a socket may not go to `to`. A datagram may not, whoever sends it:
// Apple's networking has no proxy for one, and sends it past the proxy.
static BOOL stopped(int s, const struct sockaddr *to, socklen_t size, void *caller) {
  if (!whole || !to || (to->sa_family != AF_INET && to->sa_family != AF_INET6)) return NO;
  int kind = 0;
  socklen_t n = sizeof kind;
  getsockopt(s, SOL_SOCKET, SO_TYPE, &kind, &n);
  if (kind != SOCK_DGRAM && !of_app(caller)) return NO;
  char name[NI_MAXHOST] = "?", port[NI_MAXSERV] = "?";
  getnameinfo(to, size, name, sizeof name, port, sizeof port, NI_NUMERICHOST | NI_NUMERICSERV);
  refused([NSString stringWithFormat:@"%s %s:%s", kind == SOCK_DGRAM ? "datagram" : "connect", name, port]);
  errno = ECONNREFUSED;
  return YES;
}

static int my_connect(int s, const struct sockaddr *to, socklen_t size) {
  return stopped(s, to, size, __builtin_return_address(0)) ? -1 : connect(s, to, size);
}

static int my_connectx(int s, const sa_endpoints_t *to, sae_associd_t a, unsigned flags, const struct iovec *v, unsigned n, size_t *sent, sae_connid_t *c) {
  return to && stopped(s, to->sae_dstaddr, to->sae_dstaddrlen, __builtin_return_address(0)) ? -1 : connectx(s, to, a, flags, v, n, sent, c);
}

static ssize_t my_sendto(int s, const void *b, size_t n, int flags, const struct sockaddr *to, socklen_t size) {
  return stopped(s, to, size, __builtin_return_address(0)) ? -1 : sendto(s, b, n, flags, to, size);
}

static ssize_t my_sendmsg(int s, const struct msghdr *m, int flags) {
  return m && stopped(s, m->msg_name, m->msg_namelen, __builtin_return_address(0)) ? -1 : sendmsg(s, m, flags);
}

// CFNetwork's older calls take their proxy as a property of the stream.
static CFReadStreamRef my_http(CFAllocatorRef a, CFHTTPMessageRef m) {
  CFReadStreamRef s = CFReadStreamCreateForHTTPRequest(a, m);
  if (whole && s) CFReadStreamSetProperty(s, kCFStreamPropertyHTTPProxy, (__bridge CFTypeRef)by_name);
  return s;
}

static void my_pair(CFAllocatorRef a, CFStringRef host, UInt32 port, CFReadStreamRef *r, CFWriteStreamRef *w) {
  CFStreamCreatePairWithSocketToHost(a, host, port, r, w);
  if (!whole) return;
  CFDictionaryRef to = (__bridge CFDictionaryRef)@{@"kCFStreamPropertyCONNECTProxyHost" : @"127.0.0.1", @"kCFStreamPropertyCONNECTProxyPort" : by_name[@"HTTPPort"]};
  if (r && *r) CFReadStreamSetProperty(*r, CFSTR("kCFStreamPropertyCONNECTProxy"), to);
  if (w && *w) CFWriteStreamSetProperty(*w, CFSTR("kCFStreamPropertyCONNECTProxy"), to);
}

#define INTERPOSE(mine, theirs) \
  __attribute__((used, section("__DATA,__interpose"))) static const void *theirs##_pair[2] = {(const void *)mine, (const void *)theirs}
INTERPOSE(my_getaddrinfo, getaddrinfo);
INTERPOSE(my_connect, connect);
INTERPOSE(my_connectx, connectx);
INTERPOSE(my_sendto, sendto);
INTERPOSE(my_sendmsg, sendmsg);
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
INTERPOSE(my_http, CFReadStreamCreateForHTTPRequest);
INTERPOSE(my_pair, CFStreamCreatePairWithSocketToHost);
#pragma clang diagnostic pop

// Replaces a method, and gives what was there.
static IMP swap(Class c, SEL s, id block) {
  Method m = class_getInstanceMethod(c, s);
  IMP now = imp_implementationWithBlock(block), was = method_getImplementation(m);
  if (class_addMethod(c, s, now, method_getTypeEncoding(m))) return was;
  return method_setImplementation(class_getInstanceMethod(c, s), now);
}

static NSURLSessionConfiguration *routed(NSURLSessionConfiguration *how) {
  how = [how copy];
  // A background session runs in another process, which knows this one only.
  if (how.identifier) how.connectionProxyDictionary = by_name;
  else how.proxyConfigurations = @[proxy];
  return how;
}

static void route_sessions(void) {
  Class its = object_getClass(NSURLSession.class);
  SEL s = @selector(sessionWithConfiguration:delegate:delegateQueue:);
  __block IMP was = swap(its, s, ^(Class c, NSURLSessionConfiguration *how, id delegate, NSOperationQueue *q) {
    return ((id (*)(Class, SEL, id, id, id))was)(c, s, routed(how), delegate, q);
  });
  SEL one = @selector(sessionWithConfiguration:);
  __block IMP one_was = swap(its, one, ^(Class c, NSURLSessionConfiguration *how) {
    return ((id (*)(Class, SEL, id))one_was)(c, one, routed(how));
  });
}

static void route_web_views(void) {
  SEL s = @selector(initWithFrame:configuration:);
  __block IMP was = swap(WKWebView.class, s, ^(id me, CGRect frame, WKWebViewConfiguration *how) {
    how.websiteDataStore.proxyConfigurations = @[proxy];
    return ((id (*)(id, SEL, CGRect, id))was)(me, s, frame, how);
  });
}

__attribute__((constructor)) static void start(void) {
  const char *port = getenv("SPUL_WORLD"), *route = getenv("SPUL_ROUTE");
  if (!port || !route) return;
  // Where the app is. On macOS its files are two folders further in.
  uint32_t size = sizeof bundle;
  _NSGetExecutablePath(bundle, &size);
  char real[PATH_MAX];
  if (realpath(bundle, real)) strlcpy(bundle, real, sizeof bundle);
  char *end = strstr(bundle, ".app/");
  if (end) end[5] = 0;
  proxy = nw_proxy_config_create_http_connect(nw_endpoint_create_host("127.0.0.1", port), NULL);
  NSNumber *n = @(atoi(port));
  by_name = @{@"HTTPEnable" : @1, @"HTTPProxy" : @"127.0.0.1", @"HTTPPort" : n, @"HTTPSEnable" : @1, @"HTTPSProxy" : @"127.0.0.1", @"HTTPSPort" : n};
  nw_proxy_config_set_failover_allowed(proxy, false);
  if (!getenv("SPUL_NO_PROXY")) nw_privacy_context_add_proxy(NW_DEFAULT_PRIVACY_CONTEXT, proxy);
  whole = strcmp(route, "all") == 0;
  if (!whole) return;
  route_sessions();
  route_web_views();
}
