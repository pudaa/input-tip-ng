//! 图片 / GIF 皮肤：用户自己给的素材，形状与透明由素材决定。
//!
//! 解码走系统自带的 WIC（Windows Imaging Component），不引第三方依赖、可离线构建；
//! PNG / JPG / ICO / GIF 等 WIC 认识的格式都能读。GIF 按 /grctlext/Delay 取每帧时长，
//! 逐帧播放由 present 的节拍驱动。
//!
//! 不做圆角、不铺底色 —— 素材自带 alpha，再套一层就是把用户的图改坏了。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Interface};

use crate::skin::{Play, Rendered, Style};

/// 一帧 GIF 缺省时长（毫秒）：元数据取不到时的兜底
const DEFAULT_FRAME_MS: u32 = 100;

/// 解码好、已缩放到目标尺寸的一段像素序列。所有帧共用一个画布尺寸。
pub struct Raster {
    /// 预乘 alpha 的 BGRA，长度 = width * height * 4
    pub frames: Vec<Vec<u8>>,
    /// 每帧停留时长（毫秒），与 frames 等长；静态图只有一帧
    pub delays: Vec<u32>,
    pub width: i32,
    pub height: i32,
}

impl Raster {
    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }
}

thread_local! {
    static CACHE: RefCell<HashMap<(String, u64, i32), Rc<Raster>>> =
        RefCell::new(HashMap::new());
    /// 本线程是否已经初始化过 COM：WIC 的 CoCreateInstance 要求先初始化，
    /// 而 --preview 这类独立进程不一定走过常驻进程那段初始化
    static COM_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn ensure_com() {
    let ready = COM_READY.with(|c| c.get());
    if ready {
        return;
    }
    unsafe {
        // 已经初始化过（常驻进程是 STA）会返回 S_FALSE，忽略即可
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    COM_READY.with(|c| c.set(true));
}

/// 清空缓存（配置热加载时调用，改了图片能立刻看到）
pub fn clear_cache() {
    CACHE.with(|c| c.borrow_mut().clear());
}

/// 取某个资源的像素；`side_px` 是目标边长（等比缩放，长边贴住它）。
/// 同一个文件（路径 + 修改时间 + 目标尺寸）只解码一次。
pub fn raster(path: &str, side_px: i32) -> Option<Rc<Raster>> {
    let side_px = side_px.clamp(8, 1024);
    let stamp = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let key = (path.to_string(), stamp, side_px);
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Some(hit);
    }
    let decoded = decode(Path::new(path), side_px)?;
    let rc = Rc::new(decoded);
    CACHE.with(|c| {
        // 缓存别无限长：换皮肤时旧资源留着没用
        let mut map = c.borrow_mut();
        if map.len() > 24 {
            map.clear();
        }
        map.insert(key, rc.clone());
    });
    Some(rc)
}

/// 按经过的毫秒数挑当前该显示第几帧（循环播放）
pub fn frame_at(raster: &Raster, started: Instant) -> usize {
    if !raster.animated() {
        return 0;
    }
    let total: u32 = raster.delays.iter().copied().sum::<u32>().max(1);
    let mut t = (started.elapsed().as_millis() as u32) % total;
    for (i, delay) in raster.delays.iter().enumerate() {
        let d = (*delay).max(1);
        if t < d {
            return i;
        }
        t -= d;
    }
    raster.frames.len() - 1
}

/// 图片皮肤的一帧：解码（带缓存）→ 取首帧 → 把播放进度交回给 present。
pub fn render(path: &str, style: &Style, dpi: u32) -> Option<Rendered> {
    let scale = dpi as f32 / 96.0;
    let side_px = (style.image_size * scale).round().clamp(8.0, 512.0) as i32;
    let raster = raster(path, side_px)?;
    let pixels = raster.frames.first()?.clone();
    let (width, height) = (raster.width, raster.height);
    let play = if raster.animated() { Some(Play::new(raster)) } else { None };
    Some(Rendered { pixels, width, height, play, anchor: None })
}

fn decode(path: &Path, side_px: i32) -> Option<Raster> {
    ensure_com();
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = HSTRING::from(path.to_string_lossy().as_ref());
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(&text, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let count = decoder.GetFrameCount().unwrap_or(1).max(1);

        // (像素, 宽, 高, 该帧时长)
        let mut decoded: Vec<(Vec<u8>, i32, i32, u32)> = Vec::new();

        for i in 0..count {
            let frame = decoder.GetFrame(i).ok()?;
            let mut src_w = 0u32;
            let mut src_h = 0u32;
            frame.GetSize(&mut src_w, &mut src_h).ok()?;
            if src_w == 0 || src_h == 0 {
                continue;
            }

            // 统一转成预乘 alpha 的 32 位 BGRA（与画布的目标格式一致）
            let converter = factory.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;

            // 等比缩放到边长 side_px：长边贴住目标框
            let scale = side_px as f32 / src_w.max(src_h) as f32;
            let dst_w = ((src_w as f32 * scale).round() as i32).max(1);
            let dst_h = ((src_h as f32 * scale).round() as i32).max(1);
            let scaler = factory.CreateBitmapScaler().ok()?;
            let source: windows::Win32::Graphics::Imaging::IWICBitmapSource =
                converter.cast().ok()?;
            scaler
                .Initialize(&source, dst_w as u32, dst_h as u32, WICBitmapInterpolationModeFant)
                .ok()?;

            let stride = (dst_w * 4) as u32;
            let mut pixels = vec![0u8; (stride * dst_h as u32) as usize];
            scaler.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;

            let delay = frame_delay_ms(&frame).unwrap_or(DEFAULT_FRAME_MS);
            decoded.push((pixels, dst_w, dst_h, delay));
        }

        if decoded.is_empty() {
            crate::log::error("skin", &format!("图片解码失败（没有可用帧）: {}", path.display()));
            return None;
        }

        // 各帧尺寸一般一致；不一致时（少见的非整帧 GIF）统一居中贴到同一张画布，
        // 保证后面换帧只换像素、不动几何
        let w = decoded.iter().map(|d| d.1).max().unwrap_or(1);
        let h = decoded.iter().map(|d| d.2).max().unwrap_or(1);
        let frames: Vec<Vec<u8>> =
            decoded.iter().map(|(px, fw, fh, _)| center(px, *fw, *fh, w, h)).collect();
        let delays: Vec<u32> = decoded.iter().map(|d| d.3).collect();

        Some(Raster { frames, delays, width: w, height: h })
    }
}

/// 把 fw×fh 的帧居中贴到 w×h 的画布上（都是预乘 alpha，直接拷贝即可）
fn center(src: &[u8], fw: i32, fh: i32, w: i32, h: i32) -> Vec<u8> {
    if fw == w && fh == h {
        return src.to_vec();
    }
    let mut out = vec![0u8; (w * h * 4) as usize];
    let ox = (w - fw) / 2;
    let oy = (h - fh) / 2;
    for y in 0..fh.min(h) {
        let ty = oy + y;
        if !(0..h).contains(&ty) {
            continue;
        }
        for x in 0..fw.min(w) {
            let tx = ox + x;
            if !(0..w).contains(&tx) {
                continue;
            }
            let si = ((y * fw + x) * 4) as usize;
            let di = ((ty * w + tx) * 4) as usize;
            if si + 4 <= src.len() && di + 4 <= out.len() {
                out[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
    out
}

/// GIF 每帧时长：/grctlext/Delay 的单位是 1/100 秒
fn frame_delay_ms(frame: &windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode) -> Option<u32> {
    unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        let mut prop = PROPVARIANT::default();
        reader.GetMetadataByName(&HSTRING::from("/grctlext/Delay"), &mut prop).ok()?;
        // VT_UI2
        if prop.Anonymous.Anonymous.vt.0 != 18 {
            return None;
        }
        let raw = prop.Anonymous.Anonymous.Anonymous.uiVal as u32;
        // 0 或 1 这种异常值（有些编码器不写）按缺省处理
        if raw <= 1 {
            Some(DEFAULT_FRAME_MS)
        } else {
            Some(raw * 10)
        }
    }
}

/// 诊断用：把图片解码结果摊开（--face-test 使用）
pub fn diag(path: &str, side_px: i32) -> String {
    match raster(path, side_px) {
        Some(r) => format!(
            "{} → {}x{}，{} 帧，时长 {:?}ms",
            path,
            r.width,
            r.height,
            r.frames.len(),
            r.delays
        ),
        None => format!("{path} → 解码失败"),
    }
}
