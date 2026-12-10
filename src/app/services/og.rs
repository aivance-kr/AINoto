//! OG 이미지 서버 생성 (이슈 #131). 제목을 그린 1200×630 PNG 를 `storage/og/<글id>-<버전>.png` 로 둔다.
//!
//! 버전은 제목·사이트명의 해시라 제목이 바뀌면 다른 파일이 되고, 그때 이전 버전 파일은 지운다.
//! 글을 영구 삭제하면 `remove_for` 로 생성물을 지운다. 생성에 실패하면 컨트롤러가 기본 이미지로 돌린다.

use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
use image::{ImageFormat, Rgb, RgbImage};
use sha2::{Digest, Sha256};
use std::io::Cursor;
use std::path::PathBuf;

pub const OG_DIR: &str = "storage/og";
pub const WIDTH: u32 = 1200;
pub const HEIGHT: u32 = 630;

/// 레포에 포함한 한글 폰트(Pretendard Std Bold, SIL OFL 1.1 — `assets/fonts/Pretendard-LICENSE.txt`)
static FONT_BYTES: &[u8] = include_bytes!("../../../assets/fonts/PretendardStd-Bold.ttf");

const BG: [u8; 3] = [24, 32, 56];
const ACCENT: [u8; 3] = [99, 132, 255];
const TITLE_COLOR: [u8; 3] = [255, 255, 255];
const SITE_COLOR: [u8; 3] = [170, 184, 220];
const MARGIN: f32 = 80.0;
const TITLE_PX: f32 = 76.0;
const LINE_HEIGHT: f32 = 100.0;
const MAX_LINES: usize = 3;
const SITE_PX: f32 = 36.0;

/// 제목·사이트명이 같으면 같은 값. URL 의 `?v=` 와 파일명에 쓴다.
pub fn version(title: &str, site_name: &str) -> String {
    let mut h = Sha256::new();
    h.update(title.as_bytes());
    h.update([0]);
    h.update(site_name.as_bytes());
    h.finalize()[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 글의 OG 이미지 웹 경로(절대 URL 은 호출쪽이 `base` 를 붙인다)
pub fn url_path(post_id: i64, title: &str, site_name: &str) -> String {
    format!("/og/{post_id}.png?v={}", version(title, site_name))
}

fn font() -> Result<FontRef<'static>, String> {
    FontRef::try_from_slice(FONT_BYTES).map_err(|e| format!("폰트 로드 실패: {e}"))
}

fn text_width(font: &impl Font, scale: PxScale, s: &str) -> f32 {
    let f = font.as_scaled(scale);
    s.chars().map(|c| f.h_advance(f.glyph_id(c))).sum()
}

/// 폭 `max` 안에 들어가게 줄바꿈한다. 공백이 있으면 거기서, 없으면(한글 등) 글자 단위로 끊는다.
/// `MAX_LINES` 를 넘기면 마지막 줄을 `…` 로 줄인다.
fn wrap(font: &impl Font, scale: PxScale, text: &str, max: f32) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        let mut next = cur.clone();
        next.push(c);
        if text_width(font, scale, &next) <= max {
            cur = next;
            continue;
        }
        match cur.rfind(' ') {
            Some(i) if c != ' ' => {
                let rest = cur[i + 1..].to_string();
                cur.truncate(i);
                lines.push(std::mem::take(&mut cur));
                cur = rest;
                cur.push(c);
            }
            _ => {
                lines.push(std::mem::take(&mut cur));
                if c != ' ' {
                    cur.push(c);
                }
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.len() > MAX_LINES {
        lines.truncate(MAX_LINES);
        let mut last = lines.pop().unwrap_or_default();
        while !last.is_empty() && text_width(font, scale, &format!("{last}…")) > max {
            last.pop();
        }
        lines.push(format!("{}…", last.trim_end()));
    }
    lines
}

fn draw_text(
    img: &mut RgbImage,
    font: &impl Font,
    scale: PxScale,
    x: f32,
    baseline: f32,
    s: &str,
    color: [u8; 3],
) {
    let f = font.as_scaled(scale);
    let mut cx = x;
    for c in s.chars() {
        let id = f.glyph_id(c);
        let glyph = id.with_scale_and_position(scale, point(cx, baseline));
        cx += f.h_advance(id);
        let Some(outlined) = font.outline_glyph(glyph) else {
            continue;
        };
        let b = outlined.px_bounds();
        outlined.draw(|gx, gy, cov| {
            let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
            if px < 0 || py < 0 || px >= WIDTH as i32 || py >= HEIGHT as i32 {
                return;
            }
            let p = img.get_pixel_mut(px as u32, py as u32);
            for k in 0..3 {
                p.0[k] = (p.0[k] as f32 * (1.0 - cov) + color[k] as f32 * cov).round() as u8;
            }
        });
    }
}

/// 제목을 그린 PNG 바이트. CPU 작업이라 호출쪽에서 `spawn_blocking` 으로 부른다.
pub fn render_png(title: &str, site_name: &str) -> Result<Vec<u8>, String> {
    let font = font()?;
    let mut img = RgbImage::from_pixel(WIDTH, HEIGHT, Rgb(BG));
    for y in HEIGHT - 12..HEIGHT {
        for x in 0..WIDTH {
            img.put_pixel(x, y, Rgb(ACCENT));
        }
    }
    let scale = PxScale::from(TITLE_PX);
    let lines = wrap(&font, scale, title, WIDTH as f32 - MARGIN * 2.0);
    let block = LINE_HEIGHT * lines.len() as f32;
    let top = (HEIGHT as f32 - 90.0 - block) / 2.0;
    for (i, line) in lines.iter().enumerate() {
        let baseline = top + LINE_HEIGHT * i as f32 + TITLE_PX;
        draw_text(&mut img, &font, scale, MARGIN, baseline, line, TITLE_COLOR);
    }
    let site = wrap(
        &font,
        PxScale::from(SITE_PX),
        site_name,
        WIDTH as f32 - MARGIN * 2.0,
    )
    .into_iter()
    .next()
    .unwrap_or_default();
    draw_text(
        &mut img,
        &font,
        PxScale::from(SITE_PX),
        MARGIN,
        HEIGHT as f32 - 60.0,
        &site,
        SITE_COLOR,
    );
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)
        .map_err(|e| format!("PNG 인코딩 실패: {e}"))?;
    Ok(out.into_inner())
}

fn file_path(post_id: i64, ver: &str) -> PathBuf {
    PathBuf::from(OG_DIR).join(format!("{post_id}-{ver}.png"))
}

/// 해당 글의 생성물 중 `keep` 버전(없으면 전부)이 아닌 파일을 지운다.
async fn prune(post_id: i64, keep: Option<&str>) {
    let Ok(mut dir) = tokio::fs::read_dir(OG_DIR).await else {
        return;
    };
    let prefix = format!("{post_id}-");
    let keep_name = keep.map(|v| format!("{post_id}-{v}.png"));
    while let Ok(Some(e)) = dir.next_entry().await {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) && name.ends_with(".png") && Some(&name) != keep_name.as_ref()
        {
            if let Err(err) = tokio::fs::remove_file(e.path()).await {
                tracing::warn!(error = %err, "OG 이미지 정리 실패");
            }
        }
    }
}

/// 현재 제목의 OG 이미지 파일을 돌려준다. 없으면 만들고 이전 버전은 지운다.
pub async fn ensure(post_id: i64, title: &str, site_name: &str) -> Result<PathBuf, String> {
    let ver = version(title, site_name);
    let path = file_path(post_id, &ver);
    if tokio::fs::metadata(&path).await.is_ok() {
        return Ok(path);
    }
    let (t, s) = (title.to_string(), site_name.to_string());
    let png = tokio::task::spawn_blocking(move || render_png(&t, &s))
        .await
        .map_err(|e| format!("렌더 작업 실패: {e}"))??;
    tokio::fs::create_dir_all(OG_DIR)
        .await
        .map_err(|e| format!("디렉터리 생성 실패: {e}"))?;
    // 임시 파일에 쓴 뒤 옮겨, 동시 요청이 덜 쓰인 파일을 읽지 않게 한다
    let tmp = path.with_extension(format!("tmp{}", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&tmp, &png)
        .await
        .map_err(|e| format!("파일 쓰기 실패: {e}"))?;
    if let Err(e) = tokio::fs::rename(&tmp, &path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("파일 이동 실패: {e}"));
    }
    prune(post_id, Some(&ver)).await;
    Ok(path)
}

/// 글 영구 삭제 시 생성물을 모두 지운다.
pub async fn remove_for(post_id: i64) {
    prune(post_id, None).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_changes_with_title_or_site() {
        assert_eq!(version("a", "s"), version("a", "s"));
        assert_ne!(version("a", "s"), version("b", "s"));
        assert_ne!(version("a", "s"), version("a", "t"));
        assert_eq!(version("a", "s").len(), 8);
    }

    #[test]
    fn png_has_og_size_and_text_pixels() {
        let png = render_png("한글 제목 Title", "사이트").unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
        let white = img
            .pixels()
            .filter(|p| p.0[0] > 200 && p.0[1] > 200)
            .count();
        assert!(white > 500, "제목 글자가 그려지지 않음: {white}");
    }

    #[test]
    fn long_titles_wrap_and_truncate_with_ellipsis() {
        let f = font().unwrap();
        let scale = PxScale::from(TITLE_PX);
        let max = WIDTH as f32 - MARGIN * 2.0;
        let long = "가나다라마바사 ".repeat(40);
        let lines = wrap(&f, scale, &long, max);
        assert_eq!(lines.len(), MAX_LINES);
        assert!(lines.last().unwrap().ends_with('…'));
        assert!(lines.iter().all(|l| text_width(&f, scale, l) <= max));
        assert_eq!(wrap(&f, scale, "짧은 제목", max), vec!["짧은 제목"]);
        assert!(!render_png(&long, "s").unwrap().is_empty());
    }
}
