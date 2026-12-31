//! Pictures from stores, screenshots and players. They are scaled down once and then come from the
//! disk.

use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, Asset, Global, ImageCacheError, ImageId, ImageSource, ImgResourceLoader, RenderImage,
    Resource, SharedString, Window,
};
use image::{Frame, RgbaImage};
use xcvoxel_app::AppResult;
use xcvoxel_auth::AccountRecord;

use crate::backend;

/// Memory for decoded pictures. GPUI would keep all of them until the launcher ends.
const MEMORY: usize = 64 * 1024 * 1024;

/// Pause before a picture that could not be loaded is asked for again.
const TRY_AGAIN: Duration = Duration::from_secs(30);

/// Gives a picture as soon as it is there.
pub type PictureLoader =
    Arc<dyn Fn(&mut Window, &mut App) -> Option<Result<Arc<RenderImage>, ImageCacheError>>>;

/// Decoded pictures by their file, with their size in memory and when they were last shown.
#[derive(Default)]
struct Decoded {
    pictures: HashMap<Arc<Path>, (usize, Instant)>,
    bytes: usize,
}

/// When pictures were shown for the first time, for those that have just appeared.
#[derive(Default)]
struct FirstShown(HashMap<ImageId, Instant>);

impl Global for FirstShown {}

/// How long ago a picture was shown for the first time.
pub fn shown_for(picture: &RenderImage, cx: &mut App) -> Duration {
    let first = cx.default_global::<FirstShown>();
    if first.0.len() > 4096 {
        first.0.retain(|_, since| since.elapsed() < Duration::from_secs(1));
    }
    first.0.entry(picture.id).or_insert_with(Instant::now).elapsed()
}

impl Global for Decoded {}

/// The picture in a file, once it is decoded.
fn decode(
    file: Arc<Path>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    let result = window.use_asset::<ImgResourceLoader>(&Resource::Path(file.clone()), cx)?;
    if let Ok(picture) = &result {
        let size = picture.size(0);
        let bytes = 4 * i32::from(size.width) as usize * i32::from(size.height) as usize;
        let decoded = cx.default_global::<Decoded>();
        if decoded.pictures.insert(file, (bytes, Instant::now())).is_none() {
            decoded.bytes += bytes;
            if decoded.bytes > MEMORY {
                // Wait until the window is drawn and everything visible counts as shown.
                cx.defer(forget_old_pictures);
            }
        }
    }
    Some(result)
}

fn forget_old_pictures(cx: &mut App) {
    let decoded = cx.default_global::<Decoded>();
    let is_hidden = |used: &Instant| used.elapsed() > Duration::from_secs(1);
    let mut hidden: Vec<_> = decoded
        .pictures
        .iter()
        .filter(|(_, (_, used))| is_hidden(used))
        .map(|(file, (bytes, used))| (*used, *bytes, file.clone()))
        .collect();
    hidden.sort_unstable_by_key(|(used, ..)| *used);
    let mut forgotten = Vec::new();
    for (_, bytes, file) in hidden {
        // Some room, so this does not run for every new picture.
        if decoded.bytes <= MEMORY / 4 * 3 {
            break;
        }
        decoded.bytes -= bytes;
        decoded.pictures.remove(&file);
        forgotten.push(file);
    }
    for file in forgotten {
        cx.remove_asset::<ImgResourceLoader>(&Resource::Path(file));
    }
}

fn file_result(result: AppResult<PathBuf>) -> Result<Arc<Path>, ImageCacheError> {
    match result {
        Ok(path) => Ok(Arc::from(path)),
        Err(err) => Err(ImageCacheError::Other(Arc::new(err.into()))),
    }
}

/// Pictures of one kind that could not be loaded, and when that was tried.
struct Failed<A: Asset>(HashMap<A::Source, Instant>);

impl<A: Asset> Default for Failed<A> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<A: Asset> Global for Failed<A> {}

/// Load something for a picture. GPUI would keep a failure until the launcher ends, so it is asked
/// for again when it is still shown after a pause.
fn load<A, T: Clone + Send + 'static>(
    source: &A::Source,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<T, ImageCacheError>>
where
    A: Asset<Output = Result<T, ImageCacheError>>,
    A::Source: Eq + Hash,
{
    let result = window.use_asset::<A>(source, cx)?;
    if result.is_ok() {
        return Some(result);
    }
    let failed = cx.default_global::<Failed<A>>();
    let tried = *failed.0.entry(source.clone()).or_insert_with(Instant::now);
    if tried.elapsed() < TRY_AGAIN {
        return Some(result);
    }
    failed.0.remove(source);
    cx.remove_asset::<A>(source);
    window.use_asset::<A>(source, cx)
}

/// Ask again for everything that failed, because there is a connection again.
pub fn ask_again(cx: &mut App) {
    fn forget<A: Asset>(cx: &mut App) {
        for (source, _) in std::mem::take(&mut cx.default_global::<Failed<A>>().0) {
            cx.remove_asset::<A>(&source);
        }
    }
    forget::<WebImage>(cx);
    forget::<PlayerHead>(cx);
}

/// Load the file of a picture and decode it.
fn load_file<A>(
    source: &A::Source,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>>
where
    A: Asset<Output = Result<Arc<Path>, ImageCacheError>>,
    A::Source: Eq + Hash,
{
    let file = match load::<A, _>(source, window, cx)? {
        Ok(file) => file,
        Err(err) => return Some(Err(err)),
    };
    let picture = decode(file.clone(), window, cx)?;
    if picture.is_err() && !file.exists() {
        // The cache was cleared meanwhile.
        cx.remove_asset::<ImgResourceLoader>(&Resource::Path(file));
        cx.remove_asset::<A>(source);
        window.use_asset::<A>(source, cx);
        return None;
    }
    Some(picture)
}

struct WebImage;

impl Asset for WebImage {
    type Source = (SharedString, u32);
    type Output = Result<Arc<Path>, ImageCacheError>;

    fn load(
        (url, size): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let launcher = backend::launcher(cx);
        let work = backend::start(cx, async move { launcher.web_image(&url, size).await });
        async move { file_result(work.await) }
    }
}

/// A picture from the web with at most `size` pixels per side.
pub fn web_image(url: impl Into<SharedString>, size: u32) -> ImageSource {
    let source = (url.into(), size);
    ImageSource::Custom(Arc::new(move |window, cx| load_file::<WebImage>(&source, window, cx)))
}

struct Thumbnail;

impl Asset for Thumbnail {
    type Source = PathBuf;
    type Output = Result<Arc<Path>, ImageCacheError>;

    fn load(
        image: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let launcher = backend::launcher(cx);
        let work = backend::start(cx, async move { launcher.screenshot_thumbnail(image).await });
        async move { file_result(work.await) }
    }
}

/// Small version of a screenshot.
pub fn thumbnail(image: PathBuf) -> ImageSource {
    ImageSource::Custom(Arc::new(move |window, cx| load_file::<Thumbnail>(&image, window, cx)))
}

struct PlayerHead;

impl Asset for PlayerHead {
    /// Id of the player and the address of their skin.
    type Source = (String, Option<String>);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        (uuid, skin): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let launcher = backend::launcher(cx);
        let work =
            backend::start(cx, async move { launcher.player_head(&uuid, skin.as_deref()).await });
        async move {
            match work.await {
                Ok(head) => Ok(to_picture(head)),
                Err(err) => Err(ImageCacheError::Other(Arc::new(err.into()))),
            }
        }
    }
}

/// Face of an account's player.
pub fn player_head(account: &AccountRecord) -> ImageSource {
    let source = (account.uuid.clone(), account.skin_url.clone());
    ImageSource::Custom(Arc::new(move |window, cx| load::<PlayerHead, _>(&source, window, cx)))
}

/// Hand pixels to the graphics card, which wants blue first.
pub fn to_picture(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}
