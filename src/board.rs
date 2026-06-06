use std::collections::HashMap;
use egui::{Color32, FontId, Painter, Pos2, Rect, Sense, TextureHandle, Ui, Vec2};
use shakmaty::{Board, Color, File, Rank, Role, Square};

const LIGHT_SQUARE: Color32 = Color32::from_rgb(160, 160, 160);
const DARK_SQUARE:  Color32 = Color32::from_rgb(65, 65, 65);
const SELECTED:        Color32 = Color32::from_rgba_premultiplied(100, 200, 100, 160);
const LEGAL_MOVE:      Color32 = Color32::from_rgba_premultiplied(50, 50, 200, 120);
const LAST_MOVE_ARROW: Color32 = Color32::from_rgba_premultiplied(60, 200, 90, 220);
const ARROW_COLOR:     Color32 = Color32::from_rgba_premultiplied(140, 60, 210, 210);


/// Convertit une notation UCI (ex: "e2e4") en paire de cases.
pub fn uci_to_squares(mv: &str) -> Option<(Square, Square)> {
    let b = mv.as_bytes();
    if b.len() < 4 { return None; }
    let ff = b[0].wrapping_sub(b'a') as u32;
    let fr = b[1].wrapping_sub(b'1') as u32;
    let tf = b[2].wrapping_sub(b'a') as u32;
    let tr = b[3].wrapping_sub(b'1') as u32;
    if ff > 7 || fr > 7 || tf > 7 || tr > 7 { return None; }
    Some((
        Square::from_coords(File::new(ff), Rank::new(fr)),
        Square::from_coords(File::new(tf), Rank::new(tr)),
    ))
}

fn screen_to_square(pos: Pos2, board_rect: Rect, flipped: bool) -> Option<Square> {
    let cell = board_rect.width() / 8.0;
    let rel  = pos - board_rect.min;
    if rel.x < 0.0 || rel.y < 0.0 || rel.x >= board_rect.width() || rel.y >= board_rect.height() {
        return None;
    }
    let col = (rel.x / cell) as usize;
    let row = (rel.y / cell) as usize;
    let (file, rank) = if flipped {
        (7 - col, row)
    } else {
        (col, 7 - row)
    };
    Some(Square::from_coords(File::new(file as u32), Rank::new(rank as u32)))
}

fn square_rect(sq: Square, board_rect: Rect, flipped: bool) -> Rect {
    let cell = board_rect.width() / 8.0;
    let (col, row) = if flipped {
        (7 - sq.file() as usize, sq.rank() as usize)
    } else {
        (sq.file() as usize, 7 - sq.rank() as usize)
    };
    let x = board_rect.min.x + col as f32 * cell;
    let y = board_rect.min.y + row as f32 * cell;
    Rect::from_min_size(Pos2::new(x, y), Vec2::splat(cell))
}

// ── Widget échiquier ──────────────────────────────────────────────────────────

pub struct BoardWidget<'a> {
    pub board:           &'a Board,
    pub selected:        Option<Square>,
    pub legal_dests:     &'a [Square],
    pub last_move:       Option<(Square, Square)>,
    pub interactive:     bool,
    pub analysis_arrow:  Option<(Square, Square)>,
    pub flipped:         bool,
    pub piece_textures:  &'a HashMap<(Color, Role), TextureHandle>,
}

impl<'a> BoardWidget<'a> {
    pub fn show(&self, ui: &mut Ui, size: f32) -> Option<Square> {
        let (response, painter) = ui.allocate_painter(Vec2::splat(size), Sense::click());
        let board_rect = response.rect;

        self.draw_squares(&painter, board_rect);
        self.draw_highlights(&painter, board_rect);
        self.draw_pieces(&painter, board_rect);
        self.draw_last_move_arrow(&painter, board_rect);
        self.draw_arrow(&painter, board_rect);
        self.draw_labels(&painter, board_rect);

        if self.interactive {
            response.interact_pointer_pos().and_then(|pos| {
                if response.clicked() {
                    screen_to_square(pos, board_rect, self.flipped)
                } else {
                    None
                }
            })
        } else {
            None
        }
    }

    fn draw_squares(&self, painter: &Painter, rect: Rect) {
        for rank in 0..8u32 {
            for file in 0..8u32 {
                let sq    = Square::from_coords(File::new(file), Rank::new(rank));
                let color = if (file + rank) % 2 == 0 { DARK_SQUARE } else { LIGHT_SQUARE };
                painter.rect_filled(square_rect(sq, rect, self.flipped), 0.0, color);
            }
        }
    }

    fn draw_highlights(&self, painter: &Painter, rect: Rect) {
        if let Some(sel) = self.selected {
            painter.rect_filled(square_rect(sel, rect, self.flipped), 0.0, SELECTED);
        }
        let cell = rect.width() / 8.0;
        for &dest in self.legal_dests {
            painter.circle_filled(
                square_rect(dest, rect, self.flipped).center(),
                cell * 0.18,
                LEGAL_MOVE,
            );
        }
    }

    fn draw_last_move_arrow(&self, painter: &Painter, rect: Rect) {
        let Some((from, to)) = self.last_move else { return };
        if from == to { return; }
        let cell      = rect.width() / 8.0;
        let from_c    = square_rect(from, rect, self.flipped).center();
        let to_c      = square_rect(to,   rect, self.flipped).center();
        let thickness = cell * 0.13;
        paint_arrow(painter, from_c, to_c, LAST_MOVE_ARROW, thickness);
    }

    fn draw_pieces(&self, painter: &Painter, rect: Rect) {
        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
        for rank in 0..8u32 {
            for file in 0..8u32 {
                let sq = Square::from_coords(File::new(file), Rank::new(rank));
                if let Some(piece) = self.board.piece_at(sq) {
                    if let Some(tex) = self.piece_textures.get(&(piece.color, piece.role)) {
                        let sr = square_rect(sq, rect, self.flipped);
                        painter.image(tex.id(), sr, uv, Color32::WHITE);
                    }
                }
            }
        }
    }

    fn draw_arrow(&self, painter: &Painter, rect: Rect) {
        let Some((from, to)) = self.analysis_arrow else { return };
        if from == to { return; }
        let cell      = rect.width() / 8.0;
        let from_c    = square_rect(from, rect, self.flipped).center();
        let to_c      = square_rect(to,   rect, self.flipped).center();
        let thickness = cell * 0.13;
        paint_arrow(painter, from_c, to_c, ARROW_COLOR, thickness);
    }

    fn draw_labels(&self, painter: &Painter, rect: Rect) {
        let cell = rect.width() / 8.0;
        let font = FontId::proportional(cell * 0.22);

        // Labels sur case claire → couleur sombre ; sur case sombre → couleur claire
        const LABEL_ON_LIGHT: Color32 = Color32::from_rgb(40, 40, 40);
        const LABEL_ON_DARK:  Color32 = Color32::from_rgb(130, 130, 130);

        for i in 0..8usize {
            let file_idx = if self.flipped { 7 - i } else { i };
            let f = (b'a' + file_idx as u8) as char;
            let color = if i % 2 == 0 { LABEL_ON_DARK } else { LABEL_ON_LIGHT };
            painter.text(
                Pos2::new(rect.min.x + i as f32 * cell + cell * 0.05, rect.max.y - cell * 0.22),
                egui::Align2::LEFT_BOTTOM,
                f.to_string(),
                font.clone(),
                color,
            );
        }
        for r in 0..8usize {
            let rank_num = if self.flipped { r + 1 } else { 8 - r };
            let color = if r % 2 == 0 { LABEL_ON_LIGHT } else { LABEL_ON_DARK };
            painter.text(
                Pos2::new(rect.min.x + cell * 0.05, rect.min.y + r as f32 * cell + cell * 0.22),
                egui::Align2::LEFT_TOP,
                rank_num.to_string(),
                font.clone(),
                color,
            );
        }
    }
}

// ── Dessin de flèche ──────────────────────────────────────────────────────────

fn paint_arrow(painter: &Painter, from: Pos2, to: Pos2, color: Color32, thickness: f32) {
    let delta = to - from;
    let len   = delta.length();
    if len < 1.0 { return; }

    let dir  = delta / len;
    let perp = Vec2::new(-dir.y, dir.x);

    let head_len  = (thickness * 3.2).min(len * 0.45);
    let head_half = thickness * 1.6;

    let line_start = from + dir * thickness;
    let line_end   = to   - dir * head_len * 0.75;

    painter.line_segment(
        [line_start, line_end],
        egui::Stroke::new(thickness, color),
    );

    painter.add(egui::Shape::convex_polygon(
        vec![to, line_end + perp * head_half, line_end - perp * head_half],
        color,
        egui::Stroke::NONE,
    ));
}
