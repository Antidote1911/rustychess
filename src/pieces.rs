use std::collections::HashMap;
use std::io::Read;
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use shakmaty::{Color, Role};

const PIECE_SIZE: u32 = 128;

pub struct PieceSet {
    pub name:     String,
    pub textures: HashMap<(Color, Role), TextureHandle>,
}

impl PieceSet {
    fn load(ctx: &Context, name: &str, zip_bytes: &[u8]) -> Self {
        let cursor = std::io::Cursor::new(zip_bytes);
        let mut archive = match zip::ZipArchive::new(cursor) {
            Ok(a) => a,
            Err(_) => return PieceSet { name: name.to_string(), textures: HashMap::new() },
        };

        let entries: &[((Color, Role), &str)] = &[
            ((Color::White, Role::King),   "wk.svg"),
            ((Color::White, Role::Queen),  "wq.svg"),
            ((Color::White, Role::Rook),   "wr.svg"),
            ((Color::White, Role::Bishop), "wb.svg"),
            ((Color::White, Role::Knight), "wn.svg"),
            ((Color::White, Role::Pawn),   "wp.svg"),
            ((Color::Black, Role::King),   "bk.svg"),
            ((Color::Black, Role::Queen),  "bq.svg"),
            ((Color::Black, Role::Rook),   "br.svg"),
            ((Color::Black, Role::Bishop), "bb.svg"),
            ((Color::Black, Role::Knight), "bn.svg"),
            ((Color::Black, Role::Pawn),   "bp.svg"),
        ];

        let mut textures = HashMap::with_capacity(12);
        for ((color, role), filename) in entries {
            let mut svg_str = String::new();
            if let Ok(mut f) = archive.by_name(filename) {
                let _ = f.read_to_string(&mut svg_str);
            }
            if svg_str.is_empty() {
                continue;
            }
            let tex_name = format!("{name}_{color:?}_{role:?}");
            if let Some(texture) = rasterize(ctx, &svg_str, tex_name) {
                textures.insert((*color, *role), texture);
            }
        }

        PieceSet { name: name.to_string(), textures }
    }
}

pub fn load_all_piece_sets(ctx: &Context) -> Vec<PieceSet> {
    vec![
        PieceSet::load(ctx, "chesscases", include_bytes!("../assets/pieces/chesscases.zip")),
        PieceSet::load(ctx, "cburnett",   include_bytes!("../assets/pieces/cburnett.zip")),
        PieceSet::load(ctx, "merida",     include_bytes!("../assets/pieces/merida.zip")),
        PieceSet::load(ctx, "alpha",      include_bytes!("../assets/pieces/alpha.zip")),
        PieceSet::load(ctx, "pixel",      include_bytes!("../assets/pieces/pixel.zip")),
    ]
}

fn rasterize(ctx: &Context, svg: &str, name: String) -> Option<TextureHandle> {
    let opts = resvg::usvg::Options::default();
    let utree = resvg::usvg::Tree::from_str(svg, &opts).ok()?;
    let svgw = utree.size().width();
    let svgh = utree.size().height();

    let sx = PIECE_SIZE as f32 / svgw;
    let sy = PIECE_SIZE as f32 / svgh;
    let mut pixmap = tiny_skia::Pixmap::new(PIECE_SIZE, PIECE_SIZE)?;
    resvg::render(&utree, tiny_skia::Transform::from_scale(sx, sy), &mut pixmap.as_mut());

    let straight = premul_to_straight(pixmap.data());
    let image = ColorImage::from_rgba_unmultiplied(
        [PIECE_SIZE as usize, PIECE_SIZE as usize],
        &straight,
    );
    Some(ctx.load_texture(name, image, TextureOptions::LINEAR))
}

fn premul_to_straight(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(4) {
        let (r, g, b, a) = (chunk[0], chunk[1], chunk[2], chunk[3]);
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(&[r, g, b, 255]);
        } else {
            out.push((r as u16 * 255 / a as u16) as u8);
            out.push((g as u16 * 255 / a as u16) as u8);
            out.push((b as u16 * 255 / a as u16) as u8);
            out.push(a);
        }
    }
    out
}
