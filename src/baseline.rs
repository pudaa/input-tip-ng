//! 像素基线：把渲染管线的产物落成可逐字节比对的快照。
//!
//! 为什么要有它：接下来要把 `symbol.rs` 拆成「呈现 + 皮肤」，这是纯重构，
//! 而纯重构最容易出的问题就是「看着一样、其实差一像素」。有了这份基线，
//! 改完跑一次 `--baseline-check`，差异落在哪个状态、哪个 DPI 一秒就能定位。
//!
//! 两条约定：
//! 1. 基线是**本机**的网，不是跨机器产物。字形栅格化依赖字体版本与 D2D 的
//!    软件光栅器，换一台机器哈希必然不同 —— 所以清单里记了字体名与字号，
//!    换机器时先看这几行对不对，别拿跨机器的哈希互相比较。
//! 2. 只记录「内容」，不记录落点。落点由呈现层算，属于另一件事；
//!    这里把窗口摆到屏幕外，保证命令行跑基线时屏幕上不会闪出什么东西。

use std::io::Write;
use std::path::Path;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

use crate::config::{AppConfig, Look, SymbolTheme};
use crate::skin::Face;
use crate::state::InputState;
use crate::{placement, present, skin};

/// 清单格式版本：改字段就升级它，免得旧基线被当成本轮的
const FORMAT: &str = "input-tip-ng-pixel-baseline-1";
/// 覆盖的四档缩放：100% / 125% / 150% / 200%
const DPIS: [u32; 4] = [96, 120, 144, 192];
const STATES: [InputState; 6] = [
    InputState::Cn,
    InputState::En,
    InputState::Caps,
    InputState::Us,
    InputState::Jp,
    InputState::Kr,
];
/// 把分层窗口摆到屏幕外：show() 会真的把窗口挪到落点，摆远一点就不会闪
const OFFSCREEN: i32 = -20000;

/// 一帧的「要画什么」：与具体渲染尺寸无关
enum Plan {
    Text { text: String, bg: u32 },
    /// 探针素材的绝对路径：清单里不存路径，换目录后仍然能重现
    Image { path: String },
    Dot { bg: u32 },
}

struct Spec {
    name: String,
    plan: Plan,
}

/// 清单里的一行：一帧的尺寸、落点与哈希
struct Row {
    name: String,
    dpi: u32,
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    hash: u64,
    file: String,
}

/// 基线用的假光标。放在屏幕外：`show()` 会按它算真实落点并真的把分层窗口挪过去，
/// 摆在这里就既能走到定位逻辑、又不会在桌面上闪出一块牌子。
fn probe_caret() -> RECT {
    RECT { left: OFFSCREEN, top: OFFSCREEN, right: OFFSCREEN + 2, bottom: OFFSCREEN + 22 }
}

pub fn run(dir: Option<&str>) -> i32 {
    let Some(dir) = dir else {
        eprintln!("用法: input-tip-ng --baseline <输出目录>");
        return 2;
    };
    match record(Path::new(dir)) {
        Ok(n) => {
            println!("已记录 {n} 帧像素基线 → {dir}");
            println!("改动渲染代码后跑 --baseline-check {dir} 逐字节比对");
            0
        }
        Err(e) => {
            eprintln!("基线生成失败: {e}");
            1
        }
    }
}

pub fn check(dir: Option<&str>) -> i32 {
    let Some(dir) = dir else {
        eprintln!("用法: input-tip-ng --baseline-check <基线目录>");
        return 2;
    };
    match verify(Path::new(dir)) {
        Ok(0) => 0,
        Ok(_) => 1,
        Err(e) => {
            eprintln!("比对失败: {e}");
            1
        }
    }
}

fn verify(dir: &Path) -> Result<usize, String> {
    let (font, size, rows) = read_manifest(dir)?;
    let cfg = AppConfig::load_quiet();
    let theme = cfg.symbol_theme();
    // 字体/字号变了，哈希本来就该变，先说清楚，免得对着数字瞎猜
    if font != theme.font || (size - theme.size).abs() > 0.01 {
        println!(
            "注意：基线用 {} {}pt，当前 {} {}pt —— 外观参数变了，差异属预期",
            font, size, theme.font, theme.size
        );
    }
    let specs = build_specs(&cfg, dir);
    let hwnd = open_window()?;
    let mut bad = 0usize;
    let mut checked = 0usize;
    for row in &rows {
        let Some(spec) = specs.iter().find(|s| s.name == row.name) else {
            println!(
                "MISMATCH {} @ {}dpi：基线里有这一帧，当前配置产不出它",
                row.name, row.dpi
            );
            bad += 1;
            continue;
        };
        let face = face_of(spec);
        let (snap, (sx, sy)) = match render(hwnd, &face, &theme, row.dpi) {
            Some(v) => v,
            None => {
                println!("MISMATCH {} @ {}dpi：渲染返回空", row.name, row.dpi);
                bad += 1;
                continue;
            }
        };
        checked += 1;
        if snap.width != row.width || snap.height != row.height {
            println!(
                "MISMATCH {} @ {}dpi：尺寸 {}x{} → {}x{}",
                row.name, row.dpi, row.width, row.height, snap.width, snap.height
            );
            bad += 1;
            continue;
        }
        // 落点比的是 show 真正返回的坐标，不是重算一遍 place()：这样呈现层
        // 哪天自己另写了一套算式，这里立刻会红。
        if sx != row.x || sy != row.y {
            println!(
                "MISMATCH {} @ {}dpi：落点 ({},{}) → ({},{})（像素没变，位置挪了）",
                row.name, row.dpi, row.x, row.y, sx, sy
            );
            bad += 1;
            continue;
        }
        let hash = fnv1a(&snap.pixels);
        if hash != row.hash {
            println!(
                "MISMATCH {} @ {}dpi：像素哈希 0x{:016x} → 0x{:016x}（尺寸一致，内容变了）",
                row.name, row.dpi, row.hash, hash
            );
            bad += 1;
            continue;
        }
        // 哈希一致已经足够；顺带比一次文件字节，能抓到「清单被手改」这种情况
        if let Ok(stored) = std::fs::read(dir.join(&row.file)) {
            if let Some(pixels) = bmp_pixels(&stored) {
                if pixels != snap.pixels {
                    println!(
                        "MISMATCH {} @ {}dpi：哈希一致但 BMP 内容不同，清单可能被改过",
                        row.name, row.dpi
                    );
                    bad += 1;
                }
            }
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    // 必须在 return 之前放掉 D2D/DWrite，否则进程退出码会被改成 0x87A
    present::release();
    if bad == 0 {
        println!("PASS {checked} 帧逐字节一致（{}）", dir.display());
        Ok(0)
    } else {
        println!("FAIL {bad} / {} 帧不一致", rows.len());
        Ok(bad)
    }
}

fn record(dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let cfg = AppConfig::load_quiet();
    let theme = cfg.symbol_theme();
    let hwnd = open_window()?;

    // 图片皮肤也要有基线：现写一张确定性的 24 位 BMP，让 WIC 真去解码缩放。
    // 不用用户自己的素材 —— 基线不能依赖「老大桌面上有没有这个文件」。
    write_probe_bmp(&dir.join("probe.bmp")).map_err(|e| e.to_string())?;
    let specs = build_specs(&cfg, dir);

    let mut rows = Vec::new();
    for spec in &specs {
        let face = face_of(spec);
        for dpi in DPIS {
            let (snap, (sx, sy)) = render(hwnd, &face, &theme, dpi)
                .ok_or_else(|| format!("{} @ {dpi}dpi 渲染失败", spec.name))?;
            let file = format!("{}-{dpi}.bmp", spec.name);
            write_bmp(&dir.join(&file), &snap.pixels, snap.width, snap.height)
                .map_err(|e| format!("写 {file} 失败: {e}"))?;
            let (x, y) = placement::place(
                &probe_caret(),
                (snap.width, snap.height),
                dpi,
                &policy_of(&theme),
                None,
            );
            // 录制时也校验一次：show 的落点必须等于 place() 算的，否则基线本身就是歪的
            if (sx, sy) != (x, y) {
                return Err(format!(
                    "{} @ {dpi}dpi 落点不一致：show 给 ({sx},{sy})，place() 算 ({x},{y})",
                    spec.name
                ));
            }
            rows.push(Row {
                name: spec.name.clone(),
                dpi,
                width: snap.width,
                height: snap.height,
                x,
                y,
                hash: fnv1a(&snap.pixels),
                file,
            });
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    present::release();
    write_manifest(dir, &theme, &rows)?;
    Ok(rows.len())
}

/// 六个状态（按当前配置的渲染器出图）+ 一张图片探针，顺序固定（清单可 diff）。
///
/// 内容是跟着配置走的：同一份基线目录配同一份 fixture，换 fixture 就换一套
/// （chip 一套、dot 一套），所以 `--baseline-check` 必须和录制时用同一份配置。
fn build_specs(cfg: &AppConfig, dir: &Path) -> Vec<Spec> {
    let mut specs: Vec<Spec> = STATES
        .iter()
        .map(|s| Spec {
            name: s.key().to_string(),
            plan: match cfg.symbol_look(*s) {
                Look::Text { text, bg } => Plan::Text { text, bg },
                Look::Image { path } => Plan::Image { path },
                Look::Dot { bg } => Plan::Dot { bg },
                // 机器人不进基线：它的像素随时钟变（眨眼），逐字节比对没有意义。
                // 要用它做验收，得先能固定时钟（见 PLAN 里的待办）。
                Look::Robot { .. } => Plan::Text { text: s.key().to_string(), bg: 0x808080 },
            },
        })
        .collect();
    specs.push(Spec {
        name: "IMG".to_string(),
        plan: Plan::Image { path: dir.join("probe.bmp").display().to_string() },
    });
    specs
}

fn face_of(spec: &Spec) -> Face<'_> {
    match &spec.plan {
        Plan::Text { text, bg } => Face::Text { text, bg: *bg },
        Plan::Image { path } => Face::Image { path },
        Plan::Dot { bg } => Face::Dot { bg: *bg },
    }
}

/// 落点策略：基线钉的是「配置 → 落点」整条链，所以这里也照配置来
fn policy_of(theme: &SymbolTheme) -> placement::Policy {
    placement::Policy {
        offset: (theme.offset_x, theme.offset_y),
        anchor: theme.anchor,
        gap: theme.anchor_gap,
        shift: theme.anchor_shift,
        align: theme.anchor_align,
    }
}

fn open_window() -> Result<HWND, String> {
    let hwnd = present::create();
    if hwnd.0.is_null() {
        return Err("创建离屏渲染窗口失败".into());
    }
    // 基线不需要任何过渡：直接落定，免得 Cross 把两帧混在一起
    present::set_switch_ms(0);
    present::set_animate(false);
    Ok(hwnd)
}

/// 渲染一帧。`pos` 传 None，让 `show()` 自己按光标算落点 —— 基线要连「位置怎么算的」一起钉住。
fn render(hwnd: HWND, face: &Face, theme: &SymbolTheme, dpi: u32) -> Option<(present::Snapshot, (i32, i32))> {
    let style = skin::Style {
        fg: theme.fg,
        font: &theme.font,
        size: theme.size,
        weight: theme.weight,
        opacity: theme.opacity,
        corner: theme.corner,
        image_size: theme.image_size,
        dot_size: theme.dot_size,
        robot_size: theme.robot_size,
    };
    // caret 只影响落点，给一个固定的假光标即可；落点本身由 pos 参数压掉
    let caret = probe_caret();
    // 落点取配置：基线要钉的是「配置 → 落点」这条链，写死 (0,0) 就漏了这条
    let shown = present::show(hwnd, face, &style, &caret, dpi, &policy_of(theme), None)?;
    let snap = present::snapshot()?;
    Some((snap, (shown.0, shown.1)))
}

fn write_manifest(dir: &Path, theme: &SymbolTheme, rows: &[Row]) -> Result<(), String> {
    let mut out = String::new();
    out.push_str(FORMAT);
    out.push('\n');
    out.push_str("# 本机基线，换机器请重录：字形栅格化随字体版本变化\n");
    out.push_str(&format!("font={}\n", theme.font));
    out.push_str(&format!("size={}\n", theme.size));
    out.push_str(&format!("weight={}\n", theme.weight));
    out.push_str(&format!("corner={}\n", theme.corner));
    out.push_str(&format!("opacity={}\n", theme.opacity));
    out.push_str(&format!("fg=0x{:06X}\n", theme.fg));
    out.push_str("name\tdpi\twidth\theight\tx\ty\tfnv1a64\tfile\n");
    for r in rows {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t0x{:016x}\t{}\n",
            r.name, r.dpi, r.width, r.height, r.x, r.y, r.hash, r.file
        ));
    }
    let mut f = std::fs::File::create(dir.join("manifest.txt")).map_err(|e| e.to_string())?;
    f.write_all(out.as_bytes()).map_err(|e| e.to_string())
}

fn read_manifest(dir: &Path) -> Result<(String, f32, Vec<Row>), String> {
    let path = dir.join("manifest.txt");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{} 读不到（先跑 --baseline 生成）: {e}", path.display()))?;
    let mut font = String::new();
    let mut size = 0.0f32;
    let mut rows = Vec::new();
    let mut header_seen = false;
    let mut rows_seen = false;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !header_seen {
            if line != FORMAT {
                return Err(format!("清单格式不认识（首行是 {line:?}）"));
            }
            header_seen = true;
            continue;
        }
        if line.starts_with("name\tdpi\t") {
            rows_seen = true;
            continue;
        }
        if !rows_seen {
            if let Some((k, v)) = line.split_once('=') {
                match k {
                    "font" => font = v.to_string(),
                    "size" => size = v.parse().unwrap_or(0.0),
                    _ => {}
                }
            }
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 8 {
            continue;
        }
        rows.push(Row {
            name: cols[0].to_string(),
            dpi: cols[1].parse().unwrap_or(0),
            width: cols[2].parse().unwrap_or(0),
            height: cols[3].parse().unwrap_or(0),
            x: cols[4].parse().unwrap_or(0),
            y: cols[5].parse().unwrap_or(0),
            hash: u64::from_str_radix(cols[6].trim_start_matches("0x"), 16).unwrap_or(0),
            file: cols[7].to_string(),
        });
    }
    if !header_seen || rows.is_empty() {
        return Err("清单是空的".into());
    }
    Ok((font, size, rows))
}

/// 注意：这是 FNV-1a 的**变体**，prime 写成 `0x1000_0000_01b3`，而标准值是 `0x100000001b3`
/// （多一位，实际等于 `0x1000000001b3`）。它只用来给快照与文件名加指纹，不参与任何外部协议，
/// 所以一直没纠正；改动它会作废已提交的 `manifest.txt` 与已释放的 DLL 文件名，故保持原样。
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// 32 位 BGRA（top-down）BMP，给人工核对用；不做底色合成
fn write_bmp(path: &Path, pixels: &[u8], w: i32, h: i32) -> std::io::Result<()> {
    std::fs::write(path, encode_bmp(pixels, w, h)?)
}

/// 把一帧 BGRA 像素编码成 BMP 字节（top-down、32 位、无压缩）。
///
/// 从 `write_bmp` 里抽出来是为了能单测：编码是纯函数，文件 IO 只剩一行。
fn encode_bmp(pixels: &[u8], w: i32, h: i32) -> std::io::Result<Vec<u8>> {
    if w <= 0 || h <= 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "尺寸非法"));
    }
    let image_size = pixels.len();
    let mut out = Vec::with_capacity(54 + image_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + image_size) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(-h).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(image_size as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(pixels);
    Ok(out)
}

/// 从 32 位 BMP 里取像素段（只认我们自己写出来的那种）
fn bmp_pixels(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return None;
    }
    let offset = u32::from_le_bytes(bytes.get(10..14)?.try_into().ok()?) as usize;
    if offset >= bytes.len() {
        return None;
    }
    Some(bytes[offset..].to_vec())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn px() -> Vec<u8> {
        // 2x2 的 BGRA：四块不同颜色，翻转/错位一眼能看出
        vec![
            0, 0, 255, 255, // 红
            0, 255, 0, 255, // 绿
            255, 0, 0, 255, // 蓝
            255, 255, 255, 255, // 白
        ]
    }

    #[test]
    fn encode_writes_a_top_down_32bpp_header() {
        let pixels = px();
        let out = encode_bmp(&pixels, 2, 2).expect("应当编码成功");
        assert_eq!(&out[0..2], b"BM");
        assert_eq!(out.len(), 54 + pixels.len());
        let u32_at = |at: usize| u32::from_le_bytes(out[at..at + 4].try_into().unwrap());
        assert_eq!(u32_at(2), (54 + pixels.len()) as u32, "文件大小");
        assert_eq!(u32_at(10), 54, "像素起始偏移");
        assert_eq!(u32_at(14), 40, "BITMAPINFOHEADER 大小");
        assert_eq!(u32_at(18), 2, "宽度");
        assert_eq!(i32::from_le_bytes(out[22..26].try_into().unwrap()), -2, "负高度表示 top-down");
        assert_eq!(u16::from_le_bytes(out[26..28].try_into().unwrap()), 1, "planes");
        assert_eq!(u16::from_le_bytes(out[28..30].try_into().unwrap()), 32, "位深");
        assert_eq!(u32_at(30), 0, "无压缩");
        assert_eq!(u32_at(34), pixels.len() as u32, "像素数据大小");
    }

    #[test]
    fn encode_then_decode_round_trips_pixels() {
        // `--baseline-check` 靠这条路径读回快照，编码与解码必须严格互逆
        let pixels = px();
        let out = encode_bmp(&pixels, 2, 2).unwrap();
        assert_eq!(bmp_pixels(&out), Some(pixels));
    }

    #[test]
    fn encode_rejects_non_positive_size() {
        assert!(encode_bmp(&[], 0, 2).is_err());
        assert!(encode_bmp(&[], 2, 0).is_err());
        assert!(encode_bmp(&[], -1, 2).is_err());
    }

    #[test]
    fn bmp_pixels_rejects_foreign_input() {
        assert_eq!(bmp_pixels(b"not a bmp at all"), None);
        // 头里有 BM，但像素偏移越界
        let mut fake = vec![0u8; 54];
        fake[0..2].copy_from_slice(b"BM");
        fake[10..14].copy_from_slice(&100u32.to_le_bytes());
        assert_eq!(bmp_pixels(&fake), None);
    }

    #[test]
    fn fnv1a_pins_the_current_variant() {
        // 空串只走 offset basis，与标准 FNV-1a 一致
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        // 非空值受那个非标准 prime 影响，与标准向量 0xaf63dc4c8601ec8c 不同。
        // 这里钉住的是「当前实现」，改算法会同时让已提交的 manifest 全部失效。
        assert_eq!(fnv1a(b"a"), 0xaf74_d84c_8601_ec8c);
    }
}

/// 图片皮肤的探针素材：16x12 的四象限色块（24 位 BMP，WIC 能直接读）。
/// 四块颜色互不相同，缩放后一旦翻转/错位立刻能看出来。
fn write_probe_bmp(path: &Path) -> std::io::Result<()> {
    const W: i32 = 16;
    const H: i32 = 12;
    // (B, G, R)
    let quad = [(0u8, 0u8, 255u8), (0, 255, 0), (255, 0, 0), (255, 255, 255)];
    let image_size = (W * 3 * H) as usize;
    let mut out = Vec::with_capacity(54 + image_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + image_size) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&W.to_le_bytes());
    // 24 位 BMP 是 bottom-up，下面按「屏幕上方最后写」来填
    out.extend_from_slice(&H.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(image_size as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for row in 0..H {
        let y = H - 1 - row;
        for x in 0..W {
            let idx = (if y < H / 2 { 0 } else { 2 }) + (if x < W / 2 { 0 } else { 1 });
            let (b, g, r) = quad[idx];
            out.push(b);
            out.push(g);
            out.push(r);
        }
    }
    std::fs::write(path, out)
}
