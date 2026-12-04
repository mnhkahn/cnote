#import <AppKit/AppKit.h>
#import <UserNotifications/UserNotifications.h>

@interface CNoteNotifications : NSObject <UNUserNotificationCenterDelegate>
@end
@implementation CNoteNotifications
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
      willPresentNotification:(UNNotification *)notification
        withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completion {
    completion(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList |
               UNNotificationPresentationOptionSound);
}
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completion {
    NSString *target = response.notification.request.content.userInfo[@"url"];
    if (![target isKindOfClass:NSString.class] || ![target hasPrefix:@"cnote://"]) {
        target = @"cnote://tool/trello";
    }
    NSURL *url = [NSURL URLWithString:target];
    dispatch_async(dispatch_get_main_queue(), ^{
        if (url) {
            [[NSWorkspace sharedWorkspace] openURL:url];
        }
    });
    completion();
}
@end

static UNUserNotificationCenter *CNoteCenter(void) {
    // Command-line tests are not app bundles; UserNotifications would throw.
    if (![[NSBundle mainBundle].bundlePath hasSuffix:@".app"]) return nil;
    static CNoteNotifications *delegate;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        delegate = [CNoteNotifications new];
        [UNUserNotificationCenter currentNotificationCenter].delegate = delegate;
    });
    return [UNUserNotificationCenter currentNotificationCenter];
}
void cnote_notifications_install(void) {
    (void)CNoteCenter();
}
void cnote_notifications_prepare(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [CNoteCenter() requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound
                                   completionHandler:^(BOOL granted, NSError *error) {
            (void)granted;
            if (error) NSLog(@"CNote notification authorization failed: %@", error);
        }];
    });
}
void cnote_notification_send_url(const char *identifier, const char *title, const char *body, const char *url) {
    if (!identifier || !title || !body) return;
    NSString *key = [NSString stringWithUTF8String:identifier];
    NSString *heading = [NSString stringWithUTF8String:title];
    NSString *text = [NSString stringWithUTF8String:body];
    NSString *target = url ? [NSString stringWithUTF8String:url] : @"cnote://tool/trello";
    dispatch_async(dispatch_get_main_queue(), ^{
        UNUserNotificationCenter *center = CNoteCenter();
        if (!center) return;
        // Cancel any pending fallback schedule with the same identifier before immediate delivery.
        [center removePendingNotificationRequestsWithIdentifiers:@[key]];
        UNMutableNotificationContent *content = [UNMutableNotificationContent new];
        content.title = heading;
        content.body = text;
        content.sound = [UNNotificationSound defaultSound];
        if (target.length > 0) {
            content.userInfo = @{@"url": target};
        }
        UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:key content:content trigger:nil];
        [center addNotificationRequest:request withCompletionHandler:^(NSError *error) {
            if (error) NSLog(@"CNote notification delivery failed: %@", error);
        }];
    });
}
void cnote_notification_send(const char *identifier, const char *title, const char *body) {
    cnote_notification_send_url(identifier, title, body, "cnote://tool/trello");
}
void cnote_notifications_sync_reminders(const char *json) {
    if (!json) return;
    NSString *raw = [NSString stringWithUTF8String:json];
    if (!raw) return;
    NSData *data = [raw dataUsingEncoding:NSUTF8StringEncoding];
    NSArray *items = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![items isKindOfClass:NSArray.class]) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        UNUserNotificationCenter *center = CNoteCenter();
        if (!center) return;
        [center getPendingNotificationRequestsWithCompletionHandler:^(NSArray<UNNotificationRequest *> *requests) {
            NSMutableArray<NSString *> *stale = [NSMutableArray array];
            for (UNNotificationRequest *req in requests) {
                if ([req.identifier hasPrefix:@"reminder-due-"]) {
                    [stale addObject:req.identifier];
                }
            }
            if (stale.count > 0) {
                [center removePendingNotificationRequestsWithIdentifiers:stale];
            }
            for (id entry in items) {
                if (![entry isKindOfClass:NSDictionary.class]) continue;
                NSString *key = entry[@"id"];
                NSString *heading = entry[@"title"];
                NSString *text = entry[@"body"];
                NSString *target = entry[@"url"];
                NSNumber *delay = entry[@"delay"];
                if (![key isKindOfClass:NSString.class] || ![heading isKindOfClass:NSString.class] ||
                    ![text isKindOfClass:NSString.class] || ![delay isKindOfClass:NSNumber.class]) {
                    continue;
                }
                NSTimeInterval interval = delay.doubleValue;
                if (interval < 1.0) continue;
                UNMutableNotificationContent *content = [UNMutableNotificationContent new];
                content.title = heading;
                content.body = text;
                content.sound = [UNNotificationSound defaultSound];
                if ([target isKindOfClass:NSString.class] && target.length > 0) {
                    content.userInfo = @{@"url": target};
                }
                UNTimeIntervalNotificationTrigger *trigger =
                    [UNTimeIntervalNotificationTrigger triggerWithTimeInterval:interval repeats:NO];
                UNNotificationRequest *request =
                    [UNNotificationRequest requestWithIdentifier:key content:content trigger:trigger];
                [center addNotificationRequest:request withCompletionHandler:^(NSError *error) {
                    if (error) NSLog(@"CNote reminder schedule failed: %@", error);
                }];
            }
        }];
    });
}
