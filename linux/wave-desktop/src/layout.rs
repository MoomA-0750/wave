//! デスクトップの窓の並び（ライブラリのグリッドの列と、区画の幅）の計算。
//! Windows（Wave.Core/Layout/DesktopLayout.cs）・Mac（DesktopLayout.swift）と同じ値にそろえる。

/// タイルの大きさの設定ごとの、タイルの最小の幅（px）。
pub fn min_tile(size: &str) -> f64 {
    match size {
        "small" => 72.0,
        "large" => 128.0,
        _ => 96.0,
    }
}

/// 使える幅に、最小の幅以上のタイルを何列置けるかと、1 列の幅（間を含む）を返す。
/// 列の幅は使える幅を列の数で割った値なので、右に余りが溜まらない。
pub fn grid(available: f64, min_tile: f64, gap: f64) -> (usize, f64) {
    if available <= 0.0 {
        return (1, min_tile + gap);
    }
    let columns = (((available + 0.001) / (min_tile + gap)).floor() as usize).max(1);
    (columns, (available / columns as f64 * 100.0).floor() / 100.0)
}

pub const LIBRARY_DEFAULT: f64 = 300.0;
pub const LIBRARY_MIN: f64 = 200.0;
pub const LIBRARY_MAX: f64 = 480.0;
pub const RIGHT_DEFAULT: f64 = 340.0;
pub const RIGHT_MIN: f64 = 280.0;
pub const RIGHT_MAX: f64 = 560.0;
/// 中央のページに必ず残す幅。
pub const CENTER_MIN: f64 = 360.0;

/// 覚えた幅を、今の窓の幅に収まるよう縮めて返す（覚えた値そのものは変えない）。
/// まず右の欄を、次にライブラリを下限まで縮め、それでも足りなければ下限のまま。
pub fn fit(window: f64, library: f64, right: f64, show_right: bool, chrome: f64) -> (f64, f64) {
    let mut library = library.clamp(LIBRARY_MIN, LIBRARY_MAX);
    let mut right = if show_right { right.clamp(RIGHT_MIN, RIGHT_MAX) } else { 0.0 };
    let room = window - chrome - CENTER_MIN;
    let mut over = library + right - room;
    if over > 0.0 && show_right {
        let cut = over.min(right - RIGHT_MIN);
        right -= cut;
        over -= cut;
    }
    if over > 0.0 {
        library = (library - over).max(LIBRARY_MIN);
    }
    (library, right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_fills_width_evenly() {
        for (available, min, gap, columns) in [(300.0, 96.0, 4.0, 3), (299.0, 96.0, 4.0, 2), (480.0, 96.0, 4.0, 4), (480.0, 72.0, 4.0, 6), (480.0, 128.0, 4.0, 3), (50.0, 96.0, 4.0, 1)] {
            let (c, slot) = grid(available, min, gap);
            assert_eq!(c, columns, "{available} {min}");
            assert!(slot - gap >= min || c == 1);
            let rest = available - slot * c as f64;
            assert!((0.0..=1.0).contains(&rest));
        }
    }

    #[test]
    fn tile_sizes() {
        assert!(min_tile("small") < min_tile("medium"));
        assert!(min_tile("medium") < min_tile("large"));
        assert_eq!(min_tile("medium"), min_tile(""));
    }

    #[test]
    fn fit_keeps_remembered_widths_when_roomy() {
        assert_eq!(fit(1600.0, 320.0, 400.0, true, 32.0), (320.0, 400.0));
    }

    #[test]
    fn fit_shrinks_right_pane_first_then_library() {
        assert_eq!(fit(1000.0, 400.0, 400.0, true, 32.0), (328.0, 280.0));
        assert_eq!(fit(700.0, 400.0, 400.0, true, 32.0), (LIBRARY_MIN, RIGHT_MIN));
    }

    #[test]
    fn fit_clamps_out_of_range_values() {
        assert_eq!(fit(3000.0, 9999.0, 340.0, false, 32.0), (LIBRARY_MAX, 0.0));
        assert_eq!(fit(3000.0, 10.0, 10.0, true, 32.0), (LIBRARY_MIN, RIGHT_MIN));
    }
}
