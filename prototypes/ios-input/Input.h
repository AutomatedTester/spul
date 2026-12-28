#import <Foundation/Foundation.h>

/// The clock in the app connects here. Listens anew, and returns the port.
int spul_listen(void);
bool spul_accept(double seconds);
NSString *_Nullable spul_ask(NSString *_Nonnull line);

/// XCUITest waits for an app to be at rest before and after what it does.
/// This makes it not wait. Returns the methods it found to change.
NSArray<NSString *> *_Nonnull spul_waits(bool wanted);

/// Hands touches to the system as XCUITest does, but asks nothing of the app.
/// Each step is [kind, x, y, seconds]; kind is 0 down, 1 move, 2 up.
/// `done` gets nil or an error, once the system has taken them all.
void spul_touch(NSArray<NSArray<NSNumber *> *> *_Nonnull steps, void (^_Nonnull done)(NSString *_Nullable));
void spul_type(NSString *_Nonnull text, void (^_Nonnull done)(NSString *_Nullable));
