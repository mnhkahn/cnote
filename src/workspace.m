#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#import <Security/Security.h>
#include <stdint.h>
#include <string.h>
#import <objc/runtime.h>

@interface CNoteWebHost : NSObject
@property(nonatomic, weak) WKWebView *view;
@property(nonatomic) void *context;
@property(nonatomic) void (*event)(void *, int);
@property(nonatomic) void (*releaseContext)(void *);
@property(nonatomic) BOOL closing;
@property(nonatomic) NSUInteger closeGeneration;
@property(nonatomic, strong) id menuObserver;
- (void)requestClose;
- (void)refreshWorkspace:(id)sender;
@end
@implementation CNoteWebHost
- (void)dealloc { if (_menuObserver) [NSNotificationCenter.defaultCenter removeObserver:_menuObserver]; if (_releaseContext) _releaseContext(_context); }
- (void)refreshWorkspace:(id)sender { if (self.event) self.event(self.context, 0); }
- (void)requestClose {
    if (self.closing) return;
    self.closing = YES;
    NSUInteger generation = ++self.closeGeneration;
    __block BOOL answered = NO;
    void (^fallback)(void) = ^{
        if (answered || self.closeGeneration != generation) return;
        answered = YES;
        if (self.event) self.event(self.context, 1);
    };
    WKWebView *view = self.view;
    if (!view) { fallback(); return; }
    [view evaluateJavaScript:@"!!(window.cnote&&typeof cnote.action==='function')" completionHandler:^(id value, NSError *error) {
        if (answered || self.closeGeneration != generation) return;
        if (error || ![value boolValue]) fallback();
        else {
            // Finish the health probe before asking the editor to serialize
            // large drafts. Saving itself must never be subject to the timer.
            answered = YES;
            [self.view evaluateJavaScript:@"cnote.action('close')" completionHandler:^(id value, NSError *error) {
                if (error && self.closeGeneration == generation && self.event) self.event(self.context, 1);
            }];
        }
    }];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), fallback);
}
@end
static const char webHostKey;
static void guardContextMenu(NSMenu *menu, CNoteWebHost *host) {
    for (NSMenuItem *item in menu.itemArray) {
        // WebKit's context menu may dispatch straight to its page proxy instead
        // of calling WKWebView.reload. Replace that actual menu action too.
        if ([item.title isEqualToString:@"Reload"] || [item.title isEqualToString:@"重新载入"] || [item.title isEqualToString:@"重新加载"]) {
            item.title = @"刷新当前工作区";
            item.target = host;
            item.action = @selector(refreshWorkspace:);
        }
        if (item.submenu) guardContextMenu(item.submenu, host);
    }
}
static id cnoteHostReload(id view, SEL selector) {
    CNoteWebHost *host = objc_getAssociatedObject(view, &webHostKey);
    if (host.event) host.event(host.context, 0);
    return nil;
}
static void cnoteHostReloadAction(id view, SEL selector, id sender) { cnoteHostReload(view, selector); }
int cnote_web_host_attach(void *pointer, void *context, void (*event)(void *, int), void (*releaseContext)(void *)) {
    if (!NSThread.isMainThread || !pointer || !event) return 0;
    WKWebView *view = (__bridge WKWebView *)pointer;
    if (objc_getAssociatedObject(view, &webHostKey)) return 0;
    // Add overrides to the app-owned Wry class; changing an existing NSView's
    // runtime class can invalidate AppKit/KVO storage used during layout.
    Class base = object_getClass(view);
    class_addMethod(base, @selector(reload), (IMP)cnoteHostReload, "@@:");
    class_addMethod(base, @selector(reloadFromOrigin), (IMP)cnoteHostReload, "@@:");
    class_addMethod(base, NSSelectorFromString(@"reload:"), (IMP)cnoteHostReloadAction, "v@:@");
    class_addMethod(base, NSSelectorFromString(@"reloadFromOrigin:"), (IMP)cnoteHostReloadAction, "v@:@");
    CNoteWebHost *host = [CNoteWebHost new];
    host.view = view; host.context = context; host.event = event; host.releaseContext = releaseContext;
    __weak CNoteWebHost *weakHost = host;
    host.menuObserver = [NSNotificationCenter.defaultCenter addObserverForName:NSMenuDidBeginTrackingNotification object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
        CNoteWebHost *host = weakHost;
        if (host.view.window && host.view.window == NSApp.mainWindow && [note.object isKindOfClass:NSMenu.class]) guardContextMenu(note.object, host);
    }];
    objc_setAssociatedObject(view, &webHostKey, host, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    return 1;
}
int cnote_web_host_close(void *pointer) {
    if (!NSThread.isMainThread || !pointer) return 0;
    CNoteWebHost *host = objc_getAssociatedObject((__bridge id)pointer, &webHostKey);
    if (!host) return 0;
    [host requestClose];
    return 1;
}
void cnote_web_host_cancel_close(void *pointer) {
    CNoteWebHost *host = pointer ? objc_getAssociatedObject((__bridge id)pointer, &webHostKey) : nil;
    host.closing = NO; host.closeGeneration++;
}

// Each image export owns a fresh panel and keeps it alive until its callback.
// Schedule presentation outside GPUI's update and attach it to the main window.
static NSSavePanel *imageSavePanel;
static BOOL imageSavePending = NO;
int cnote_image_save_prompt(const char *directory, const char *name, void *context,
                           void (*callback)(void *, int, const char *)) {
    if (![NSThread isMainThread] || imageSavePending || !directory || !name || !callback) return 0;
    NSWindow *parent = NSApp.mainWindow;
    if (!parent || !parent.visible || parent.attachedSheet) return 0;
    NSString *folder = [NSString stringWithUTF8String:directory];
    NSString *filename = [NSString stringWithUTF8String:name];
    if (!folder || !filename) return 0;
    imageSavePending = YES;
    CFRunLoopPerformBlock(CFRunLoopGetMain(), kCFRunLoopDefaultMode, ^{
        __block BOOL completed = NO;
        void (^finish)(int, const char *) = ^(int status, const char *path) {
            if (completed) return;
            completed = YES;
            imageSavePanel = nil;
            imageSavePending = NO;
            NSLog(@"CNote image save panel: %@", status == 1 ? @"selected" : status == 0 ? @"cancelled" : @"failed");
            callback(context, status, path);
        };
        @try {
            if (!parent.visible || parent.attachedSheet) { finish(-1, NULL); return; }
            imageSavePanel = [[NSSavePanel alloc] init];
            imageSavePanel.directoryURL = [NSURL fileURLWithPath:folder isDirectory:YES];
            imageSavePanel.nameFieldStringValue = filename;
            imageSavePanel.canCreateDirectories = YES;
            [imageSavePanel beginSheetModalForWindow:parent completionHandler:^(NSModalResponse response) {
                NSURL *url = imageSavePanel.URL;
                if (response == NSModalResponseOK && url.isFileURL) {
                    finish(1, url.fileSystemRepresentation);
                } else {
                    finish(response == NSModalResponseCancel ? 0 : -1, NULL);
                }
            }];
            NSLog(@"CNote image save panel: presented");
        } @catch (NSException *exception) {
            // Do not log file names, paths, or exception userInfo.
            NSLog(@"CNote image save panel: presentation exception");
            finish(-1, NULL);
        }
    });
    CFRunLoopWakeUp(CFRunLoopGetMain());
    return 1;
}

static NSAlert *settingsSheet;
static BOOL testSettings;

@interface CNoteSettingsTarget : NSObject
@property(nonatomic, assign) void *context;
@property(nonatomic, assign) void (*logoutCallback)(void *);
@property(nonatomic, assign) int (*saveAiCallback)(void *, const char *, const char *, const char *, char *, size_t);
@property(nonatomic, assign) int (*fetchModelsCallback)(const char *, const char *, char **, char *, size_t);
@property(nonatomic, assign) void (*freeStringCallback)(char *);
@property(nonatomic, weak) NSTextField *statusLabel;
@property(nonatomic, weak) NSAlert *alert;
@property(nonatomic, weak) NSWindow *parent;
@property(nonatomic, weak) NSTabView *tabs;
@property(nonatomic, weak) NSTabViewItem *homeworkTab;
@property(nonatomic, weak) NSPopUpButton *providerPopup;
@property(nonatomic, weak) NSTextField *urlField;
@property(nonatomic, weak) NSSecureTextField *tokenField;
@property(nonatomic, weak) NSComboBox *modelField;
@property(nonatomic, weak) NSButton *fetchButton;
@property(nonatomic, weak) NSTextField *errorLabel;
@property(nonatomic, assign) BOOL aiHasToken;
- (void)logoutClicked:(NSButton *)sender;
- (void)providerChanged:(NSPopUpButton *)sender;
- (void)fetchModelsClicked:(NSButton *)sender;
- (void)fetchModelsSilent:(BOOL)silent;
- (void)saveClicked:(NSButton *)sender;
@end

@implementation CNoteSettingsTarget
- (void)logoutClicked:(NSButton *)sender {
    sender.enabled = NO;
    sender.title = @"已退出登录";
    if (self.statusLabel) self.statusLabel.stringValue = @"OneDrive：已退出登录";
    if (self.logoutCallback) self.logoutCallback(self.context);
}
- (void)providerChanged:(NSPopUpButton *)sender {
    NSString *presetUrl = sender.selectedItem.representedObject;
    if (presetUrl.length > 0) {
        self.urlField.stringValue = presetUrl;
        self.errorLabel.stringValue = @"";
        [self fetchModelsSilent:YES];
    }
}
- (void)showAiError:(NSString *)message focus:(NSView *)field {
    self.errorLabel.stringValue = message ?: @"保存模型配置失败";
    if (self.tabs && self.homeworkTab) {
        [self.tabs selectTabViewItem:self.homeworkTab];
    }
    if (field && self.alert.window) {
        [self.alert.window makeFirstResponder:field];
    }
}
- (void)fetchModelsClicked:(NSButton *)sender {
    (void)sender;
    [self fetchModelsSilent:NO];
}
- (void)fetchModelsSilent:(BOOL)silent {
    if (!self.fetchModelsCallback) return;
    if (!silent && self.alert.window) {
        [self.alert.window makeFirstResponder:nil];
    }
    NSCharacterSet *ws = [NSCharacterSet whitespaceAndNewlineCharacterSet];
    NSString *u = [self.urlField.stringValue stringByTrimmingCharactersInSet:ws] ?: @"";
    NSString *t = [self.tokenField.stringValue stringByTrimmingCharactersInSet:ws] ?: @"";
    if (u.length == 0) {
        if (!silent) [self showAiError:@"请先填写模型接口 URL" focus:self.urlField];
        return;
    }
    NSURL *parsed = [NSURL URLWithString:u];
    NSString *scheme = parsed.scheme.lowercaseString;
    if (!parsed || !parsed.host.length || (![scheme isEqualToString:@"http"] && ![scheme isEqualToString:@"https"])) {
        if (!silent) [self showAiError:@"模型接口 URL 必须以 http:// 或 https:// 开头" focus:self.urlField];
        return;
    }

    if (!silent) {
        self.errorLabel.stringValue = @"";
        self.fetchButton.enabled = NO;
        self.fetchButton.title = @"拉取中";
    }
    int (*fetchFn)(const char *, const char *, char **, char *, size_t) = self.fetchModelsCallback;
    void (*freeFn)(char *) = self.freeStringCallback;
    __weak CNoteSettingsTarget *weakSelf = self;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        char *rawModels = NULL;
        char errBuf[512] = {0};
        int ok = fetchFn(u.UTF8String, t.UTF8String, &rawModels, errBuf, sizeof(errBuf));
        NSString *joined = (ok && rawModels) ? [NSString stringWithUTF8String:rawModels] : nil;
        if (rawModels && freeFn) freeFn(rawModels);
        NSString *errMsg = (!ok && errBuf[0]) ? [NSString stringWithUTF8String:errBuf] : @"拉取模型列表失败";
        dispatch_async(dispatch_get_main_queue(), ^{
            CNoteSettingsTarget *strongSelf = weakSelf;
            if (!strongSelf) return;
            strongSelf.fetchButton.enabled = YES;
            strongSelf.fetchButton.title = @"拉取";
            if (ok && joined.length > 0) {
                NSArray<NSString *> *models = [joined componentsSeparatedByString:@"\n"];
                NSString *current = strongSelf.modelField.stringValue;
                [strongSelf.modelField removeAllItems];
                [strongSelf.modelField addItemsWithObjectValues:models];
                if (current.length > 0) {
                    strongSelf.modelField.stringValue = current;
                } else if (models.count > 0) {
                    strongSelf.modelField.stringValue = models.firstObject;
                }
                if (!silent) strongSelf.errorLabel.stringValue = @"";
            } else if (!silent) {
                [strongSelf showAiError:errMsg focus:nil];
            }
        });
    });
}
- (void)saveClicked:(NSButton *)sender {
    (void)sender;
    if (self.alert.window) {
        [self.alert.window makeFirstResponder:nil];
    }
    NSCharacterSet *ws = [NSCharacterSet whitespaceAndNewlineCharacterSet];
    NSString *u = [self.urlField.stringValue stringByTrimmingCharactersInSet:ws] ?: @"";
    NSString *t = [self.tokenField.stringValue stringByTrimmingCharactersInSet:ws] ?: @"";
    NSString *m = [self.modelField.stringValue stringByTrimmingCharactersInSet:ws] ?: @"";

    if (u.length > 0 || t.length > 0 || m.length > 0) {
        if (u.length == 0) {
            [self showAiError:@"请填写模型接口 URL" focus:self.urlField];
            return;
        }
        NSURL *parsed = [NSURL URLWithString:u];
        NSString *scheme = parsed.scheme.lowercaseString;
        if (!parsed || !parsed.host.length || (![scheme isEqualToString:@"http"] && ![scheme isEqualToString:@"https"])) {
            [self showAiError:@"模型接口 URL 必须以 http:// 或 https:// 开头" focus:self.urlField];
            return;
        }
        if (t.length == 0 && !self.aiHasToken) {
            [self showAiError:@"请填写 API Token" focus:self.tokenField];
            return;
        }
        if (t.length > 2048) {
            [self showAiError:@"API Token 过长" focus:self.tokenField];
            return;
        }
        if (m.length == 0) {
            [self showAiError:@"请填写模型名称" focus:self.modelField];
            return;
        }
        if (m.length > 200) {
            [self showAiError:@"模型名称过长" focus:self.modelField];
            return;
        }
    }

    if (self.saveAiCallback) {
        if (u.length == 0 && t.length == 0 && m.length == 0) {
            char errBuf[512] = {0};
            int ok = self.saveAiCallback(self.context, "", "", "", errBuf, sizeof(errBuf));
            if (!ok) {
                NSString *msg = errBuf[0] ? [NSString stringWithUTF8String:errBuf] : @"清除模型配置失败";
                [self showAiError:msg focus:nil];
                return;
            }
            self.errorLabel.stringValue = @"";
            if (self.parent && self.alert.window) {
                [self.parent endSheet:self.alert.window returnCode:NSAlertFirstButtonReturn];
            }
            return;
        }
        sender.enabled = NO;
        sender.title = @"校验中…";
        self.errorLabel.stringValue = @"";
        int (*saveFn)(void *, const char *, const char *, const char *, char *, size_t) = self.saveAiCallback;
        void *ctx = self.context;
        __weak CNoteSettingsTarget *weakSelf = self;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            char errBuf[512] = {0};
            int ok = saveFn(ctx, u.UTF8String, t.UTF8String, m.UTF8String, errBuf, sizeof(errBuf));
            NSString *msg = (!ok && errBuf[0]) ? [NSString stringWithUTF8String:errBuf] : @"保存模型配置失败";
            dispatch_async(dispatch_get_main_queue(), ^{
                CNoteSettingsTarget *strongSelf = weakSelf;
                if (!strongSelf) return;
                sender.enabled = YES;
                sender.title = @"保存";
                if (!ok) {
                    [strongSelf showAiError:msg focus:nil];
                    return;
                }
                strongSelf.errorLabel.stringValue = @"";
                if (strongSelf.parent && strongSelf.alert.window) {
                    [strongSelf.parent endSheet:strongSelf.alert.window returnCode:NSAlertFirstButtonReturn];
                }
            });
        });
        return;
    }

    self.errorLabel.stringValue = @"";
    if (self.parent && self.alert.window) {
        [self.parent endSheet:self.alert.window returnCode:NSAlertFirstButtonReturn];
    }
}
@end

static CNoteSettingsTarget *settingsTarget;

int cnote_workspace_open_settings(uint64_t current, const uint64_t *intervals, size_t count,
                                  int authenticated, const char *account,
                                  const char *ai_url, const char *ai_model, int ai_has_token,
                                  void *context,
                                  void (*logout_callback)(void *),
                                  int (*save_ai_callback)(void *, const char *, const char *, const char *, char *, size_t),
                                  int (*fetch_models_callback)(const char *, const char *, char **, char *, size_t),
                                  void (*free_string_callback)(char *),
                                  void (*callback)(void *, uint64_t)) {
    NSWindow *parent = NSApp.mainWindow;
    if (!parent || parent.attachedSheet || settingsSheet) return 0;

    NSAlert *alert = [[NSAlert alloc] init];
    alert.messageText = @"CNote 设置";
    alert.informativeText = @"";
    NSButton *save = [alert addButtonWithTitle:@"保存"];
    [alert addButtonWithTitle:@"取消"].keyEquivalent = @"\e";

    NSTabView *tabs = [[NSTabView alloc] initWithFrame:NSMakeRect(0, 0, 390, 300)];

    // Tab 1: 通用
    NSTabViewItem *generalTab = [[NSTabViewItem alloc] initWithIdentifier:@"general"];
    generalTab.label = @"通用";
    NSView *generalView = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 370, 256)];
    NSString *accountText = (authenticated && account && account[0])
        ? [NSString stringWithFormat:@"OneDrive：%@", [NSString stringWithUTF8String:account]]
        : (authenticated ? @"OneDrive：已登录" : @"OneDrive：未登录");
    NSTextField *accountLabel = [NSTextField wrappingLabelWithString:accountText];
    accountLabel.frame = NSMakeRect(16, 198, 338, 38);
    accountLabel.selectable = YES;
    accountLabel.maximumNumberOfLines = 2;

    CNoteSettingsTarget *target = [[CNoteSettingsTarget alloc] init];
    target.context = context;
    target.logoutCallback = logout_callback;
    target.saveAiCallback = save_ai_callback;
    target.fetchModelsCallback = fetch_models_callback;
    target.freeStringCallback = free_string_callback;
    target.statusLabel = accountLabel;
    target.alert = alert;
    target.parent = parent;
    target.tabs = tabs;
    target.aiHasToken = ai_has_token != 0;
    settingsTarget = target;

    NSButton *logoutButton = [NSButton buttonWithTitle:@"退出登录 OneDrive" target:target action:@selector(logoutClicked:)];
    logoutButton.frame = NSMakeRect(16, 156, 156, 30);
    logoutButton.enabled = authenticated != 0;

    [generalView addSubview:accountLabel];
    [generalView addSubview:logoutButton];
    generalTab.view = generalView;
    [tabs addTabViewItem:generalTab];

    // Tab 2: 作业
    NSTabViewItem *homeworkTab = [[NSTabViewItem alloc] initWithIdentifier:@"homework"];
    homeworkTab.label = @"作业";
    NSView *homeworkView = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 370, 256)];

    NSTextField *refreshLabel = [NSTextField labelWithString:@"刷新间隔"];
    refreshLabel.frame = NSMakeRect(12, 222, 72, 20);
    NSPopUpButton *choices = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(88, 218, 160, 26) pullsDown:NO];
    choices.accessibilityLabel = @"作业自动刷新间隔";
    for (size_t i = 0; i < count; i++) {
        [choices addItemWithTitle:[NSString stringWithFormat:@"%llu 分钟", (unsigned long long)intervals[i]]];
        choices.lastItem.tag = (NSInteger)intervals[i];
    }
    [choices selectItemWithTag:(NSInteger)current];

    NSTextField *providerLabel = [NSTextField labelWithString:@"服务商"];
    providerLabel.frame = NSMakeRect(12, 184, 72, 20);
    NSPopUpButton *providerPopup = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(88, 180, 266, 26) pullsDown:NO];
    NSArray<NSArray<NSString *> *> *providers = @[
        @[@"自定义", @""],
        @[@"OpenRouter", @"https://openrouter.ai/api/v1"],
        @[@"OpenAI", @"https://api.openai.com/v1"],
        @[@"阿里云百炼 (DashScope)", @"https://dashscope.aliyuncs.com/compatible-mode/v1"],
        @[@"硅基流动 (SiliconFlow)", @"https://api.siliconflow.cn/v1"],
        @[@"智谱 AI (BigModel)", @"https://open.bigmodel.cn/api/paas/v4"],
        @[@"月之暗面 (Kimi)", @"https://api.moonshot.cn/v1"],
        @[@"火山方舟 (豆包)", @"https://ark.cn-beijing.volces.com/api/v3"],
        @[@"Gemini (OpenAI 兼容)", @"https://generativelanguage.googleapis.com/v1beta/openai"],
    ];
    NSString *savedUrl = (ai_url && ai_url[0]) ? [[NSString stringWithUTF8String:ai_url] stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@"/"]] : @"";
    NSInteger matchedProvider = 0;
    for (NSUInteger i = 0; i < providers.count; i++) {
        [providerPopup addItemWithTitle:providers[i][0]];
        providerPopup.lastItem.representedObject = providers[i][1];
        if (providers[i][1].length > 0 && [savedUrl isEqualToString:providers[i][1]]) {
            matchedProvider = (NSInteger)i;
        }
    }
    [providerPopup selectItemAtIndex:matchedProvider];
    providerPopup.target = target;
    providerPopup.action = @selector(providerChanged:);

    NSTextField *urlLabel = [NSTextField labelWithString:@"接口 URL"];
    urlLabel.frame = NSMakeRect(12, 148, 72, 20);
    NSTextField *urlField = [[NSTextField alloc] initWithFrame:NSMakeRect(88, 146, 266, 24)];
    urlField.placeholderString = @"https://openrouter.ai/api/v1";
    if (ai_url && ai_url[0]) urlField.stringValue = [NSString stringWithUTF8String:ai_url];

    NSTextField *tokenLabel = [NSTextField labelWithString:@"API Token"];
    tokenLabel.frame = NSMakeRect(12, 114, 72, 20);
    NSSecureTextField *tokenField = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(88, 112, 266, 24)];
    tokenField.placeholderString = ai_has_token ? @"已保存（留空则保持不变）" : @"粘贴 API Token";

    NSTextField *modelLabel = [NSTextField labelWithString:@"模型名称"];
    modelLabel.frame = NSMakeRect(12, 80, 72, 20);
    NSComboBox *modelField = [[NSComboBox alloc] initWithFrame:NSMakeRect(88, 76, 206, 26)];
    modelField.editable = YES;
    modelField.completes = YES;
    modelField.numberOfVisibleItems = 10;
    modelField.placeholderString = @"点击右侧拉取或手动输入";
    if (ai_model && ai_model[0]) modelField.stringValue = [NSString stringWithUTF8String:ai_model];

    NSButton *fetchButton = [NSButton buttonWithTitle:@"拉取" target:target action:@selector(fetchModelsClicked:)];
    fetchButton.frame = NSMakeRect(298, 74, 58, 28);

    NSTextField *hint = [NSTextField wrappingLabelWithString:@"模型用于口算与听写自动阅卷（OpenAI 兼容接口），Token 存系统钥匙串。全部留空保存可清除模型配置。"];
    hint.frame = NSMakeRect(12, 32, 342, 36);
    hint.font = [NSFont systemFontOfSize:11];
    hint.textColor = [NSColor secondaryLabelColor];

    NSTextField *errorLabel = [NSTextField wrappingLabelWithString:@""];
    errorLabel.frame = NSMakeRect(12, 6, 342, 22);
    errorLabel.font = [NSFont systemFontOfSize:11];
    errorLabel.textColor = [NSColor systemRedColor];

    target.homeworkTab = homeworkTab;
    target.providerPopup = providerPopup;
    target.urlField = urlField;
    target.tokenField = tokenField;
    target.modelField = modelField;
    target.fetchButton = fetchButton;
    target.errorLabel = errorLabel;
    save.target = target;
    save.action = @selector(saveClicked:);

    [homeworkView addSubview:refreshLabel];
    [homeworkView addSubview:choices];
    [homeworkView addSubview:providerLabel];
    [homeworkView addSubview:providerPopup];
    [homeworkView addSubview:urlLabel];
    [homeworkView addSubview:urlField];
    [homeworkView addSubview:tokenLabel];
    [homeworkView addSubview:tokenField];
    [homeworkView addSubview:modelLabel];
    [homeworkView addSubview:modelField];
    [homeworkView addSubview:fetchButton];
    [homeworkView addSubview:hint];
    [homeworkView addSubview:errorLabel];
    homeworkTab.view = homeworkView;
    [tabs addTabViewItem:homeworkTab];

    alert.accessoryView = tabs;
    settingsSheet = alert;
    // Present after GPUI has released its window borrow.
    CFRunLoopPerformBlock(CFRunLoopGetMain(), kCFRunLoopDefaultMode, ^{
        if (!parent.visible || parent.attachedSheet) {
            settingsSheet = nil;
            settingsTarget = nil;
            callback(context, 0);
            return;
        }
        [alert beginSheetModalForWindow:parent completionHandler:^(NSModalResponse response) {
            if (response == NSAlertFirstButtonReturn) {
                uint64_t minutes = (uint64_t)choices.selectedTag;
                settingsSheet = nil;
                settingsTarget = nil;
                callback(context, minutes);
            } else {
                settingsSheet = nil;
                settingsTarget = nil;
                callback(context, 0);
            }
        }];
        if (ai_url && ai_url[0]) {
            [target fetchModelsSilent:YES];
        }
        if (testSettings) {
            testSettings = NO;
            NSCAssert(choices.selectedTag == 5, @"The settings sheet must select the default refresh interval");
            [choices selectItemWithTag:1];
            [save performClick:nil];
        }
    });
    CFRunLoopWakeUp(CFRunLoopGetMain());
    return 1;
}

// Keep the file alive until the picker is dismissed or the selected service
// has finished reading it, including while AirDrop waits for a recipient.
@interface CNoteImageShare : NSObject <NSSharingServicePickerDelegate, NSSharingServiceDelegate>
@property(nonatomic, strong) NSSharingServicePicker *picker;
@property(nonatomic, weak) NSView *anchor;
@property(nonatomic) NSRect anchorRect;
@property(nonatomic, copy) void (^completion)(int);
- (void)finish:(int)status;
@end

static CNoteImageShare *imageShare;

@implementation CNoteImageShare
- (void)finish:(int)status {
    void (^completion)(int) = self.completion;
    self.completion = nil;
    if (!completion) return;
    // Leave AppKit's delegate stack before releasing the picker and file.
    dispatch_async(dispatch_get_main_queue(), ^{
        imageShare = nil;
        completion(status);
    });
}
- (void)sharingServicePicker:(NSSharingServicePicker *)picker didChooseSharingService:(NSSharingService *)service {
    if (!service) [self finish:0];
}
- (id<NSSharingServiceDelegate>)sharingServicePicker:(NSSharingServicePicker *)picker delegateForSharingService:(NSSharingService *)service {
    return self;
}
- (NSView *)anchoringViewForSharingService:(NSSharingService *)service showRelativeToRect:(NSRect *)rect preferredEdge:(NSRectEdge *)edge {
    *rect = self.anchorRect;
    *edge = NSMinYEdge;
    return self.anchor;
}
- (void)sharingService:(NSSharingService *)service didShareItems:(NSArray *)items {
    [self finish:1];
}
- (void)sharingService:(NSSharingService *)service didFailToShareItems:(NSArray *)items error:(NSError *)error {
    [self finish:[error.domain isEqualToString:NSCocoaErrorDomain] && error.code == NSUserCancelledError ? 0 : -1];
}
@end

int cnote_image_share(const char *path, void *context, void (*callback)(void *, int)) {
    if (!NSThread.isMainThread || imageShare) return 0;
    NSWindow *window = NSApp.mainWindow;
    NSView *view = window.contentView;
    NSString *filename = [NSString stringWithUTF8String:path];
    if (!view || !window.visible || !filename) return 0;

    CNoteImageShare *share = [CNoteImageShare new];
    share.anchor = view;
    NSRect bounds = view.bounds;
    NSPoint point = [view convertPoint:window.mouseLocationOutsideOfEventStream fromView:nil];
    if (!NSPointInRect(point, bounds)) point = NSMakePoint(NSMidX(bounds), NSMaxY(bounds) - 36);
    share.anchorRect = NSMakeRect(point.x, point.y, 1, 1);
    share.completion = ^(int status) { callback(context, status); };
    imageShare = share;

    NSURL *file = [NSURL fileURLWithPath:filename isDirectory:NO];
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!window.visible || window.attachedSheet) { [share finish:-1]; return; }
        share.picker = [[NSSharingServicePicker alloc] initWithItems:@[file]];
        share.picker.delegate = share;
        [share.picker showRelativeToRect:share.anchorRect ofView:view preferredEdge:NSMinYEdge];
    });
    return 1;
}

// Update the existing item without asking Security.framework to return its
// old secret. keyring's set_password performs a second password read first.
int32_t cnote_keychain_write(const char *service, const char *account,
                            const unsigned char *bytes, size_t length) {
    if (!service || !account || !bytes || length > UINT32_MAX) return errSecParam;
    SecKeychainRef keychain = NULL;
    OSStatus status = SecKeychainCopyDefault(&keychain);
    if (status != errSecSuccess) return status;
    SecKeychainItemRef item = NULL;
    status = SecKeychainFindGenericPassword(keychain,
        (UInt32)strlen(service), service, (UInt32)strlen(account), account,
        NULL, NULL, &item);
    if (status == errSecSuccess) {
        status = SecKeychainItemModifyAttributesAndData(item, NULL, (UInt32)length, bytes);
    } else if (status == errSecItemNotFound) {
        status = SecKeychainAddGenericPassword(keychain,
            (UInt32)strlen(service), service, (UInt32)strlen(account), account,
            (UInt32)length, bytes, NULL);
    }
    if (item) CFRelease(item);
    CFRelease(keychain);
    return status;
}

int cnote_copy_image(const unsigned char *bytes, size_t length, const char *html) {
    if (![NSThread isMainThread] || !bytes || !length || !html) return 0;
    NSData *data = [NSData dataWithBytes:bytes length:length];
    NSImage *image = [[NSImage alloc] initWithData:data];
    if (!image) return 0;
    NSBitmapImageRep *bitmap = [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation];
    NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
    NSString *markup = [NSString stringWithUTF8String:html];
    if (!png || !markup) return 0;
    NSPasteboardItem *item = [[NSPasteboardItem alloc] init];
    [item setData:png forType:NSPasteboardTypePNG];
    [item setString:markup forType:NSPasteboardTypeHTML];
    [NSPasteboard.generalPasteboard clearContents];
    return [NSPasteboard.generalPasteboard writeObjects:@[item]] ? 1 : 0;
}

extern void cnote_theme_attach_menu(NSMenu *menu);

// NetFS performs the mount outside the UI thread. The session password stays
// in memory: it is never put in a URL, command argument, preferences or Keychain.
#import <NetFS/NetFS.h>
#import <CoreServices/CoreServices.h>
#include <sys/mount.h>
int cnote_finder_is_mounted(const char *directory) {
    struct statfs info;
    return directory && statfs(directory, &info) == 0 && strcmp(info.f_fstypename, "webdav") == 0;
}
int cnote_finder_sidebar(const char *directory, int add) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:directory] isDirectory:YES];
        LSSharedFileListRef list = LSSharedFileListCreate(NULL, kLSSharedFileListFavoriteVolumes, NULL);
        if (!list) return 0;
        CFArrayRef items = LSSharedFileListCopySnapshot(list, NULL);
        if (items) {
            for (id object in (__bridge NSArray *)items) {
                LSSharedFileListItemRef item = (__bridge LSSharedFileListItemRef)object;
                CFTypeRef owned = LSSharedFileListItemCopyProperty(item, CFSTR("com.cyeam.cnote.finder"));
                CFURLRef existing = NULL;
                LSSharedFileListItemResolve(item, kLSSharedFileListNoUserInteraction | kLSSharedFileListDoNotMountVolumes, &existing, NULL);
                BOOL matches = (owned && CFEqual(owned, kCFBooleanTrue)) || (existing && [[(__bridge NSURL *)existing path] isEqualToString:url.path]);
                if (matches) LSSharedFileListItemRemove(list, item);
                if (owned) CFRelease(owned);
                if (existing) CFRelease(existing);
            }
            CFRelease(items);
        }
        int result = 1;
        if (add) {
            NSDictionary *properties = @{@"com.cyeam.cnote.finder":@YES, (__bridge NSString *)kLSSharedFileListItemHidden:@NO};
            LSSharedFileListItemRef item = LSSharedFileListInsertItemURL(list, kLSSharedFileListItemLast,
                CFSTR("CNote"), NULL, (__bridge CFURLRef)url, (__bridge CFDictionaryRef)properties, NULL);
            result = item != NULL;
            if (item) CFRelease(item);
        }
        CFRelease(list);
        return result;
    }
}
int cnote_finder_mount(const char *address, const char *directory, const char *password) {
    @autoreleasepool {
        NSURL *url = [NSURL URLWithString:[NSString stringWithUTF8String:address]];
        NSURL *mount = [NSURL fileURLWithPath:[NSString stringWithUTF8String:directory] isDirectory:YES];
        NSMutableDictionary *options = [@{(__bridge NSString *)kNetFSAllowLoopbackKey:@YES,
            (__bridge NSString *)kNAUIOptionKey:(__bridge NSString *)kNAUIOptionNoUI} mutableCopy];
        // Finder gets an explicit CNote sidebar item from cnote_finder_sidebar.
        // Do not also advertise the loopback mount as a connected server.
        NSMutableDictionary *mountOptions = [@{
            (__bridge NSString *)kNetFSMountAtMountDirKey:@YES,
            (__bridge NSString *)kNetFSMountFlagsKey:@(MNT_DONTBROWSE)
        } mutableCopy];
        CFArrayRef points = NULL;
        int result = NetFSMountURLSync((__bridge CFURLRef)url, (__bridge CFURLRef)mount,
            CFSTR("cnote"), (__bridge CFStringRef)[NSString stringWithUTF8String:password],
            (__bridge CFMutableDictionaryRef)options, (__bridge CFMutableDictionaryRef)mountOptions, &points);
        if (points) CFRelease(points);
        return result;
    }
}

static id workspaceMonitor;
int cnote_copy_files(const char *json) {
    if (![NSThread isMainThread] || !json) return 0;
    NSData *data = [[NSString stringWithUTF8String:json] dataUsingEncoding:NSUTF8StringEncoding];
    NSArray *paths = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![paths isKindOfClass:NSArray.class] || !paths.count) return 0;
    NSMutableArray *urls = [NSMutableArray array];
    for (id path in paths) {
        if (![path isKindOfClass:NSString.class] || ![path isAbsolutePath] || ![NSFileManager.defaultManager fileExistsAtPath:path]) return 0;
        [urls addObject:[NSURL fileURLWithPath:path]];
    }
    [NSPasteboard.generalPasteboard clearContents];
    return [NSPasteboard.generalPasteboard writeObjects:urls] ? 1 : 0;
}
static void (*workspaceCallback)(unsigned int);
static NSInteger workspaceIndex(NSEvent *event) {
    NSEventModifierFlags flags = event.modifierFlags;
    if (event.type != NSEventTypeKeyDown || !(flags & NSEventModifierFlagCommand)
        || flags & (NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagShift)) return -1;
    NSString *key = event.charactersIgnoringModifiers;
    if (key.length == 1 && [key characterAtIndex:0] >= '1' && [key characterAtIndex:0] <= '7')
        return [key characterAtIndex:0] - '1';
    return -1;
}
static WKWebView *focusedWebView(NSEvent *event) {
    if (!event.window || event.window != NSApp.mainWindow) return nil;
    NSResponder *responder = event.window.firstResponder;
    if (![responder isKindOfClass:NSView.class]) return nil;
    for (NSView *view = (NSView *)responder; view; view = view.superview) {
        if ([view isKindOfClass:WKWebView.class]) return (WKWebView *)view;
    }
    return nil;
}
// Normalize arrows by their physical key codes before forwarding to WebKit.
// Control characters such as U+001E must never become editor text.
static NSEvent *navigationEvent(NSEvent *event) {
    if (event.type != NSEventTypeKeyDown) return event;
    unichar character;
    switch (event.keyCode) {
        case 123: character = NSLeftArrowFunctionKey; break;
        case 124: character = NSRightArrowFunctionKey; break;
        case 125: character = NSDownArrowFunctionKey; break;
        case 126: character = NSUpArrowFunctionKey; break;
        default: return event;
    }
    NSString *key = [NSString stringWithCharacters:&character length:1];
    if ([event.characters isEqualToString:key] && [event.charactersIgnoringModifiers isEqualToString:key]) return event;
    return [NSEvent keyEventWithType:event.type location:event.locationInWindow
        modifierFlags:event.modifierFlags timestamp:event.timestamp windowNumber:event.windowNumber
        context:nil characters:key charactersIgnoringModifiers:key isARepeat:event.isARepeat keyCode:event.keyCode];
}
// Wry's child webview overrides performKeyEquivalent: to always return NO.
// Give WebKit's implementation the arrow before GPUI's text input machinery.
static BOOL forwardNavigationKey(NSEvent *event) {
    if (event.keyCode < 123 || event.keyCode > 126) return NO;
    WKWebView *view = focusedWebView(event);
    if (!view) return NO;
    SEL selector = @selector(performKeyEquivalent:);
    BOOL (*perform)(id, SEL, NSEvent *) = (void *)[WKWebView instanceMethodForSelector:selector];
    return perform(view, selector, navigationEvent(event));
}
// Native clipboard actions emit the clipboard events used by DOM editors.
// Selection and history also need the active code editor's own document model.
static SEL editingSelector(NSEvent *event) {
    NSEventModifierFlags flags = event.modifierFlags;
    if (event.type != NSEventTypeKeyDown || !(flags & NSEventModifierFlagCommand)
        || flags & (NSEventModifierFlagControl | NSEventModifierFlagOption)) return NULL;
    NSString *key = event.charactersIgnoringModifiers.lowercaseString;
    if ([key isEqualToString:@"z"])
        return flags & NSEventModifierFlagShift ? @selector(redo:) : @selector(undo:);
    if (flags & NSEventModifierFlagShift) return NULL;
    if ([key isEqualToString:@"a"]) return @selector(selectAll:);
    if ([key isEqualToString:@"c"]) return @selector(copy:);
    if ([key isEqualToString:@"v"]) return @selector(paste:);
    if ([key isEqualToString:@"x"]) return @selector(cut:);
    if ([key isEqualToString:@"b"]) return @selector(toggleBoldface:);
    if ([key isEqualToString:@"i"]) return @selector(toggleItalics:);
    if ([key isEqualToString:@"u"]) return @selector(toggleUnderline:);
    return NULL;
}
static NSString *noteCommand(NSEvent *event) {
    NSEventModifierFlags flags = event.modifierFlags;
    if (event.type != NSEventTypeKeyDown || !(flags & NSEventModifierFlagCommand) || (flags & NSEventModifierFlagControl)) return nil;
    NSString *key = event.charactersIgnoringModifiers.lowercaseString;
    // Shift/Option can change the characters of number and punctuation keys.
    switch (event.keyCode) {
        case 18: key = @"1"; break; case 19: key = @"2"; break; case 20: key = @"3"; break;
        case 29: key = @"0"; break; case 26: key = @"7"; break; case 28: key = @"8"; break; case 25: key = @"9"; break;
        case 33: key = @"["; break; case 30: key = @"]"; break; case 42: key = @"\\"; break; case 44: key = @"/"; break;
        case 17: if (flags & NSEventModifierFlagOption) key = @"t"; break;
        case 9: if (flags & NSEventModifierFlagOption) key = @"v"; break;
    }
    NSString *chord = [NSString stringWithFormat:@"%@%@%@", flags & NSEventModifierFlagShift ? @"shift-" : @"", flags & NSEventModifierFlagOption ? @"alt-" : @"", key];
    return @{@"b":@"bold", @"i":@"italic", @"u":@"underline", @"shift-x":@"strikeThrough",
        @"e":@"inlineCode", @"shift-c":@"codeBlock", @"k":@"link", @"shift-k":@"unlink",
        @"alt-0":@"paragraph", @"alt-1":@"heading1", @"alt-2":@"heading2", @"alt-3":@"heading3",
        @"shift-7":@"insertOrderedList", @"shift-8":@"insertUnorderedList", @"shift-9":@"task", @"shift-b":@"quote",
        @"[":@"outdent", @"]":@"indent", @"shift-\\":@"removeFormat",
        @"shift-l":@"justifyLeft", @"shift-e":@"justifyCenter", @"shift-r":@"justifyRight", @"shift-j":@"justifyFull",
        @"alt-t":@"table", @"shift-alt-v":@"pastePlain", @"f":@"find", @"g":@"findNext", @"shift-g":@"findPrevious", @"p":@"print", @"/":@"shortcuts"}[chord];
}
static BOOL forwardEditingKey(NSEvent *event) {
    NSString *note = noteCommand(event);
    SEL selector = editingSelector(event);
    WKWebView *view = (selector || note) ? focusedWebView(event) : nil;
    if (!view) return NO;
    if (selector == @selector(copy:)) {
        [view evaluateJavaScript:@"!!window.cnoteDrive?.shortcut('copy')" completionHandler:^(id result, NSError *error) {
            if ((error || ![result boolValue]) && focusedWebView(event) == view) [NSApp sendAction:@selector(copy:) to:nil from:event];
        }];
        return YES;
    }
    if (note) {
        // Wry does not deliver these Command equivalents to the DOM reliably.
        // The editor checks focus, dialogs and workspace before formatting.
        if ([note isEqualToString:@"pastePlain"]) {
            NSString *text = [NSPasteboard.generalPasteboard stringForType:NSPasteboardTypeString] ?: @"";
            NSData *data = [NSJSONSerialization dataWithJSONObject:@[text] options:0 error:nil];
            NSString *args = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
            NSString *script = [NSString stringWithFormat:@"!!(window.cnote&&cnote.pastePlain(...%@))", args];
            [view evaluateJavaScript:script completionHandler:^(id result, NSError *error) {
                if (!error && ![result boolValue]) [NSApp sendAction:@selector(pasteAsPlainText:) to:nil from:event];
            }];
            return YES;
        }
        NSString *script = [NSString stringWithFormat:@"!!(window.cnoteDrive?.shortcut('%@')||(window.cnote&&cnote.formatShortcut('%@')))", note, note];
        [view evaluateJavaScript:script completionHandler:^(id result, NSError *error) {
            // Keep code-editor and text-field shortcuts working outside note content.
            if (!error && ![result boolValue] && focusedWebView(event) == view) {
                SEL equivalent = @selector(performKeyEquivalent:);
                BOOL (*perform)(id, SEL, NSEvent *) = (void *)[WKWebView instanceMethodForSelector:equivalent];
                if (!perform(view, equivalent, event)) [view.window.firstResponder keyDown:event];
            }
        }];
        return YES;
    }
    if (selector == @selector(selectAll:) || selector == @selector(undo:) || selector == @selector(redo:)) {
        NSString *command = selector == @selector(selectAll:) ? @"selectAll" : selector == @selector(undo:) ? @"undo" : @"redo";
        NSString *script = [NSString stringWithFormat:@"window.cnoteTools&&cnoteTools.workspace?cnoteTools.edit('%@'):document.execCommand('%@')", command, command];
        [view evaluateJavaScript:script completionHandler:nil];
        return YES;
    }
    return [NSApp sendAction:selector to:nil from:event];
}

int cnote_workspace_install(void (*callback)(unsigned int)) {
    if (![NSThread isMainThread]) return 0;
    workspaceCallback = callback;
    if (!workspaceMonitor) {
        workspaceMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent *(NSEvent *event) {
            NSEventModifierFlags flags = event.modifierFlags;
            if ((flags & NSEventModifierFlagDeviceIndependentFlagsMask) == NSEventModifierFlagCommand
                && [event.charactersIgnoringModifiers isEqualToString:@","]
                && focusedWebView(event)
                && [NSApp.mainMenu performKeyEquivalent:event]) return nil;
            if ((flags & NSEventModifierFlagCommand) && !(flags & (NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagShift)) && [event.charactersIgnoringModifiers.lowercaseString isEqualToString:@"q"]) {
                WKWebView *view = focusedWebView(event);
                if (view && cnote_web_host_close((__bridge void *)view)) return nil;
            }
            NSInteger index = workspaceIndex(event);
            if (index >= 0 && event.window && event.window == NSApp.mainWindow && workspaceCallback) {
                workspaceCallback((unsigned int)index);
                return nil; // Consume before WKWebView or a code editor handles Command-number.
            }
            if (forwardEditingKey(event) || forwardNavigationKey(event)) return nil;
            return focusedWebView(event) ? navigationEvent(event) : event;
        }];
    }
    return workspaceMonitor != nil;
}

// Copy the application's menu items so their checked states and GPUI actions
// stay identical in both entry points. Cocoa draws above the child WKWebView.
static NSMenu *workspaceMoreMenu(void) {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"更多"];
    NSMenuItem *theme = [[NSApp.mainMenu itemWithTitle:@"视图"].submenu itemWithTitle:@"主题"];
    if (theme) {
        NSMenuItem *copy = [theme copy];
        // A detached popup has no main-menu responder-chain context.
        for (NSMenuItem *item in copy.submenu.itemArray) item.target = NSApp.delegate;
        cnote_theme_attach_menu(copy.submenu);
        [menu addItem:copy];
    }
    NSMenuItem *update = [[NSApp.mainMenu itemWithTitle:@"窗口"].submenu itemWithTitle:@"检查更新…"];
    if (update) {
        [menu addItem:NSMenuItem.separatorItem];
        NSMenuItem *copy = [update copy];
        copy.target = NSApp.delegate;
        [menu addItem:copy];
    }
    return menu;
}
void cnote_workspace_show_more_menu(void) {
    NSWindow *window = NSApp.mainWindow;
    if (!window) return;
    NSPoint location = [window.contentView convertPoint:window.mouseLocationOutsideOfEventStream fromView:nil];
    // Run outside GPUI and the main dispatch queue. Its queue must remain free
    // to render live previews while AppKit runs the nested menu tracking loop.
    CFRunLoopPerformBlock(CFRunLoopGetMain(), kCFRunLoopDefaultMode, ^{
        if (!window.visible) return;
        [workspaceMoreMenu() popUpMenuPositioningItem:nil atLocation:location inView:window.contentView];
    });
    CFRunLoopWakeUp(CFRunLoopGetMain());
}
// Exercise the copied menu's actual GPUI action without opening a blocking popup.
void cnote_workspace_test_more_menu(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSMenu *theme = [workspaceMoreMenu() itemWithTitle:@"主题"].submenu;
        NSCAssert([theme itemWithTitle:@"深色"] != nil, @"Missing theme menu");
        NSMenuItem *item = [theme itemWithTitle:@"深色"];
        BOOL dispatched = [NSApp sendAction:item.action to:item.target from:item];
        NSCAssert(dispatched, @"Theme menu action must reach GPUI");
    });
}
void cnote_workspace_test_settings(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSMenuItem *settings = [NSApp.mainMenu.itemArray.firstObject.submenu itemWithTitle:@"设置…"];
        NSCAssert([settings.keyEquivalent isEqualToString:@","] && settings.keyEquivalentModifierMask == NSEventModifierFlagCommand,
                  @"The application menu must show Command-comma for Settings");
        testSettings = YES;
        BOOL dispatched;
        if (strcmp(getenv("CNOTE_SETTINGS_SMOKE"), "shortcut") == 0) {
            NSEvent *event = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
                modifierFlags:NSEventModifierFlagCommand timestamp:NSProcessInfo.processInfo.systemUptime
                windowNumber:NSApp.mainWindow.windowNumber context:nil characters:@","
                charactersIgnoringModifiers:@"," isARepeat:NO keyCode:43];
            dispatched = [NSApp.mainMenu performKeyEquivalent:event];
        } else {
            dispatched = [NSApp sendAction:settings.action to:NSApp.delegate from:settings];
        }
        NSCAssert(dispatched, @"Settings action must reach GPUI");
    });
}
// The smoke test posts real Cocoa key events while WKWebView is first responder.
void cnote_workspace_test_key(unsigned int index) {
    if (index > 6 || !NSApp.mainWindow) return;
    NSString *key = [NSString stringWithFormat:@"%u", index + 1];
    unsigned short codes[] = {18,19,20,21,23,22,26};
    NSEvent *event = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:NSEventModifierFlagCommand timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:NSApp.mainWindow.windowNumber context:nil characters:key
        charactersIgnoringModifiers:key isARepeat:NO keyCode:codes[index]];
    [NSApp postEvent:event atStart:NO];
}

void cnote_workspace_test_navigation(unsigned int index, int shift) {
    if (index > 3 || !NSApp.mainWindow) return;
    unichar characters[] = {NSLeftArrowFunctionKey, NSRightArrowFunctionKey, NSDownArrowFunctionKey, NSUpArrowFunctionKey};
    unsigned short codes[] = {123,124,125,126};
    NSString *key = [NSString stringWithCharacters:&characters[index] length:1];
    NSEventModifierFlags flags = NSEventModifierFlagFunction | NSEventModifierFlagNumericPad;
    if (shift) flags |= NSEventModifierFlagShift;
    NSEvent *event = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:flags timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:NSApp.mainWindow.windowNumber context:nil characters:key
        charactersIgnoringModifiers:key isARepeat:NO keyCode:codes[index]];
    [NSApp postEvent:event atStart:NO];
}
