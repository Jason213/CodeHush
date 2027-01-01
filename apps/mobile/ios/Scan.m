// iPhone 上的扫码页：全屏相机画面，系统识别出二维码后交给 Rust 判断是不是配对文本，不是就提示一句接着扫。
#import <AVFoundation/AVFoundation.h>
#import <UIKit/UIKit.h>
#import <stdbool.h>

/// 扫到了一个二维码；返回是不是配对文本，是的话扫码结束。
typedef bool (*ChScanOffer)(const char *text);
/// 没有扫到就结束了：0 用户取消，1 没有相机权限，2 没有相机或打不开。
typedef void (*ChScanEnd)(int reason);

@interface ChScanController : UIViewController <AVCaptureMetadataOutputObjectsDelegate>
@property(nonatomic) ChScanOffer offer;
@property(nonatomic) ChScanEnd end;
@property(nonatomic, strong) AVCaptureSession *session;
@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic, strong) AVCaptureVideoPreviewLayer *preview;
@property(nonatomic, strong) CAShapeLayer *shade;
@property(nonatomic, strong) CAShapeLayer *frame;
@property(nonatomic, strong) UILabel *hint;
@property(nonatomic) BOOL finished;
@end

@implementation ChScanController

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = UIColor.blackColor;
    self.preview = [AVCaptureVideoPreviewLayer layerWithSession:self.session];
    self.preview.videoGravity = AVLayerVideoGravityResizeAspectFill;
    [self.view.layer addSublayer:self.preview];

    // 取景框以外压暗。
    self.shade = [CAShapeLayer layer];
    self.shade.fillRule = kCAFillRuleEvenOdd;
    self.shade.fillColor = [UIColor colorWithWhite:0 alpha:0.5].CGColor;
    [self.view.layer addSublayer:self.shade];
    self.frame = [CAShapeLayer layer];
    self.frame.fillColor = UIColor.clearColor.CGColor;
    self.frame.strokeColor = UIColor.whiteColor.CGColor;
    self.frame.lineWidth = 3;
    [self.view.layer addSublayer:self.frame];

    self.hint = [[UILabel alloc] init];
    self.hint.text = @"对准 Mac 上显示的配对二维码";
    self.hint.textColor = UIColor.whiteColor;
    self.hint.font = [UIFont systemFontOfSize:16 weight:UIFontWeightSemibold];
    self.hint.textAlignment = NSTextAlignmentCenter;
    self.hint.numberOfLines = 0;
    [self.view addSubview:self.hint];

    UIButton *cancel = [UIButton buttonWithType:UIButtonTypeSystem];
    [cancel setTitle:@"取消" forState:UIControlStateNormal];
    [cancel setTitleColor:UIColor.whiteColor forState:UIControlStateNormal];
    cancel.titleLabel.font = [UIFont systemFontOfSize:17 weight:UIFontWeightSemibold];
    cancel.translatesAutoresizingMaskIntoConstraints = NO;
    [cancel addTarget:self action:@selector(cancel) forControlEvents:UIControlEventTouchUpInside];
    [self.view addSubview:cancel];
    [NSLayoutConstraint activateConstraints:@[
        [cancel.centerXAnchor constraintEqualToAnchor:self.view.centerXAnchor],
        [cancel.bottomAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.bottomAnchor constant:-24],
        [cancel.widthAnchor constraintGreaterThanOrEqualToConstant:120],
        [cancel.heightAnchor constraintGreaterThanOrEqualToConstant:44],
    ]];
}

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    CGRect bounds = self.view.bounds;
    CGFloat side = MIN(bounds.size.width, bounds.size.height) * 0.7;
    CGRect box = CGRectMake((bounds.size.width - side) / 2, (bounds.size.height - side) * 0.42, side, side);
    self.preview.frame = bounds;
    UIBezierPath *hole = [UIBezierPath bezierPathWithRoundedRect:box cornerRadius:24];
    UIBezierPath *all = [UIBezierPath bezierPathWithRect:bounds];
    [all appendPath:hole];
    self.shade.path = all.CGPath;
    self.frame.path = hole.CGPath;
    self.hint.frame = CGRectMake(24, CGRectGetMaxY(box) + 20, bounds.size.width - 48, 48);
}

- (void)viewWillAppear:(BOOL)animated {
    [super viewWillAppear:animated];
    // 打开相机会卡住调用的线程，放到后台。
    AVCaptureSession *session = self.session;
    dispatch_async(self.queue, ^{ [session startRunning]; });
}

- (void)viewDidDisappear:(BOOL)animated {
    [super viewDidDisappear:animated];
    AVCaptureSession *session = self.session;
    dispatch_async(self.queue, ^{ [session stopRunning]; });
}

- (UIInterfaceOrientationMask)supportedInterfaceOrientations {
    return UIInterfaceOrientationMaskPortrait;
}

- (UIStatusBarStyle)preferredStatusBarStyle {
    return UIStatusBarStyleLightContent;
}

- (void)captureOutput:(AVCaptureOutput *)output
    didOutputMetadataObjects:(NSArray<__kindof AVMetadataObject *> *)objects
              fromConnection:(AVCaptureConnection *)connection {
    (void)output;
    (void)connection;
    for (AVMetadataObject *object in objects) {
        if (self.finished || ![object isKindOfClass:AVMetadataMachineReadableCodeObject.class]) continue;
        const char *text = ((AVMetadataMachineReadableCodeObject *)object).stringValue.UTF8String;
        if (text == NULL) continue;
        if (self.offer(text)) {
            self.finished = YES;
            [[[UINotificationFeedbackGenerator alloc] init] notificationOccurred:UINotificationFeedbackTypeSuccess];
            [self dismissViewControllerAnimated:YES completion:nil];
        } else {
            self.hint.text = @"这不是轻码的配对二维码";
        }
    }
}

- (void)cancel {
    if (self.finished) return;
    self.finished = YES;
    ChScanEnd end = self.end;
    [self dismissViewControllerAnimated:YES completion:^{ end(0); }];
}

@end

/// 最上面的界面，扫码页从它弹出。
static UIViewController *ch_scan_presenter(void) {
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class]) continue;
        for (UIWindow *window in ((UIWindowScene *)scene).windows) {
            if (!window.isKeyWindow) continue;
            UIViewController *top = window.rootViewController;
            while (top.presentedViewController != nil) top = top.presentedViewController;
            return top;
        }
    }
    return nil;
}

/// 已经有权限：接好相机，弹出扫码页。
static void ch_scan_present(AVCaptureDevice *camera, ChScanOffer offer, ChScanEnd end) {
    AVCaptureSession *session = [[AVCaptureSession alloc] init];
    AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:camera error:nil];
    AVCaptureMetadataOutput *output = [[AVCaptureMetadataOutput alloc] init];
    UIViewController *presenter = ch_scan_presenter();
    if (presenter == nil || input == nil || ![session canAddInput:input] || ![session canAddOutput:output]) {
        end(2);
        return;
    }
    [session addInput:input];
    [session addOutput:output];
    ChScanController *page = [[ChScanController alloc] init];
    page.offer = offer;
    page.end = end;
    page.session = session;
    page.queue = dispatch_queue_create("com.codehush.next.mobile.scan", DISPATCH_QUEUE_SERIAL);
    // 接到会话上之后才能指定只认二维码。
    [output setMetadataObjectsDelegate:page queue:dispatch_get_main_queue()];
    output.metadataObjectTypes = @[AVMetadataObjectTypeQRCode];
    page.modalPresentationStyle = UIModalPresentationFullScreen;
    [presenter presentViewController:page animated:YES completion:nil];
}

/// 打开相机扫码。扫到配对文本时 offer 返回 true，扫码页自己关闭；没有扫到就结束时调用一次 end。
void ch_scan_start(ChScanOffer offer, ChScanEnd end) {
    dispatch_async(dispatch_get_main_queue(), ^{
        // 没有相机(例如模拟器)时不必先问权限。
        AVCaptureDevice *camera = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
        if (camera == nil) {
            end(2);
            return;
        }
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL granted) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (granted) {
                    ch_scan_present(camera, offer, end);
                } else {
                    end(1);
                }
            });
        }];
    });
}
