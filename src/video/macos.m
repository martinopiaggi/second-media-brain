#import <AVFoundation/AVFoundation.h>
#import <Accelerate/Accelerate.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>

static NSURL *fileURL(const char *path) {
    return [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
}

// Rust owns the destination and allocates only after we know the decoded dimensions.
extern uint8_t *smb_pixels(void *image, uint32_t width, uint32_t height);

bool smb_thumbnail(const char *path, uint32_t edge, bool video, void *image) {
    @autoreleasepool {
        NSURL *url = fileURL(path);
        CGImageRef frame = NULL;
        if (!video) {
            CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
            if (!source) return false;
            NSDictionary *options = @{
                (__bridge NSString *)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
                (__bridge NSString *)kCGImageSourceCreateThumbnailWithTransform: @YES,
                (__bridge NSString *)kCGImageSourceThumbnailMaxPixelSize: @(edge)
            };
            frame = CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
            CFRelease(source);
        } else {
            AVAssetImageGenerator *generator = [AVAssetImageGenerator assetImageGeneratorWithAsset:[AVURLAsset URLAssetWithURL:url options:nil]];
            generator.appliesPreferredTrackTransform = YES;
            generator.maximumSize = CGSizeMake(edge, edge);
            frame = [generator copyCGImageAtTime:kCMTimeZero actualTime:NULL error:NULL];
        }
        if (!frame) return false;
        size_t w = CGImageGetWidth(frame), h = CGImageGetHeight(frame);
        uint8_t *pixels = w <= edge && h <= edge ? smb_pixels(image, w, h) : NULL;
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef context = pixels ? CGBitmapContextCreate(pixels, w, h, 8, 4 * w, space,
            kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst) : NULL;
        CGColorSpaceRelease(space);
        if (context) {
            CGContextDrawImage(context, CGRectMake(0, 0, w, h), frame);
            CGContextRelease(context);
            vImage_Buffer bitmap = {pixels, h, w, w * 4};
            vImageUnpremultiplyData_BGRA8888(&bitmap, &bitmap, kvImageNoFlags);
        }
        CGImageRelease(frame);
        return context != NULL;
    }
}

@interface SMBMovie : NSObject
@property(nonatomic, strong) AVPlayer *player;
@property(nonatomic, strong) AVPlayerItemVideoOutput *output;
@property(nonatomic) BOOL paused;
@end

@implementation SMBMovie
- (void)loop:(NSNotification *)note {
    [self.player seekToTime:kCMTimeZero];
    if (!self.paused) [self.player play];
}
- (void)dealloc {
    [[NSNotificationCenter defaultCenter] removeObserver:self];
    [_player pause];
}
@end

void *smb_movie_open(const char *path, bool muted) {
    @autoreleasepool {
        SMBMovie *movie = [SMBMovie new];
        AVPlayerItem *item = [AVPlayerItem playerItemWithURL:fileURL(path)];
        AVAssetTrack *track = [item.asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        if (track && !CGAffineTransformIsIdentity(track.preferredTransform)) {
            // Have AVFoundation apply the preferred transform in the composition. Video output
            // then delivers presentation-oriented buffers; smb_frame only scales them.
            item.videoComposition = [AVVideoComposition videoCompositionWithPropertiesOfAsset:item.asset];
        }
        movie.output = [[AVPlayerItemVideoOutput alloc] initWithPixelBufferAttributes:@{
            (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)
        }];
        [item addOutput:movie.output];
        movie.player = [AVPlayer playerWithPlayerItem:item];
        movie.player.muted = muted;
        [[NSNotificationCenter defaultCenter] addObserver:movie selector:@selector(loop:)
            name:AVPlayerItemDidPlayToEndTimeNotification object:item];
        [movie.player play];
        return (__bridge_retained void *)movie;
    }
}

void smb_movie_close(void *movie) { CFRelease(movie); }
bool smb_paused(SMBMovie *movie) { return movie.paused; }
bool smb_muted(SMBMovie *movie) { return movie.player.muted; }
void smb_mute(SMBMovie *movie, bool muted) { movie.player.muted = muted; }
void smb_toggle(SMBMovie *movie) {
    movie.paused = !movie.paused;
    if (movie.paused) [movie.player pause];
    else [movie.player play];
}
double smb_position(SMBMovie *movie) { return CMTimeGetSeconds(movie.player.currentTime); }
double smb_duration(SMBMovie *movie) { return CMTimeGetSeconds(movie.player.currentItem.duration); }
void smb_seek_movie(SMBMovie *movie, double seconds) {
    [movie.player seekToTime:CMTimeMakeWithSeconds(seconds, 600) toleranceBefore:kCMTimeZero toleranceAfter:kCMTimeZero];
}
void smb_size(SMBMovie *movie, uint32_t *width, uint32_t *height) {
    CGSize size = movie.player.currentItem.presentationSize;
    *width = size.width;
    *height = size.height;
}
bool smb_failed(SMBMovie *movie) {
    return movie.player.status == AVPlayerStatusFailed || movie.player.currentItem.status == AVPlayerItemStatusFailed;
}

bool smb_frame(SMBMovie *movie, uint32_t width, uint32_t height, void *image) {
    @autoreleasepool {
        CMTime time = movie.player.currentTime;
        if (![movie.output hasNewPixelBufferForItemTime:time]) return true;
        CVPixelBufferRef buffer = [movie.output copyPixelBufferForItemTime:time itemTimeForDisplay:NULL];
        if (!buffer) return true;
        bool ok = false;
        if (CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_32BGRA &&
            CVPixelBufferLockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly) == kCVReturnSuccess) {
            size_t w = CVPixelBufferGetWidth(buffer), h = CVPixelBufferGetHeight(buffer);
            double scale = fmin(1, fmin((double)width / w, (double)height / h));
            uint32_t dw = MAX(1, lround(w * scale)), dh = MAX(1, lround(h * scale));
            vImage_Buffer src = {CVPixelBufferGetBaseAddress(buffer), h, w, CVPixelBufferGetBytesPerRow(buffer)};
            vImage_Buffer dst = {smb_pixels(image, dw, dh), dh, dw, dw * 4};
            ok = dst.data && vImageScale_ARGB8888(&src, &dst, NULL, kvImageNoFlags) == kvImageNoError;
            CVPixelBufferUnlockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly);
        }
        CVPixelBufferRelease(buffer);
        return ok;
    }
}
