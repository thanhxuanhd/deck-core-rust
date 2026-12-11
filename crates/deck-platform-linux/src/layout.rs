//! Keeping a desktop layout joined when displays change size. Shared by the
//! GNOME and X11 backends. No OS calls here.

/// New positions for rectangles `(x, y, width, height)` that change to the
/// sizes in `sizes`, so neighbours stay joined: whatever lies wholly to the
/// right of a rectangle moves by its change in width, whatever lies wholly
/// below by its change in height. The result starts at 0, 0, as Mutter and
/// the X screen require.
pub fn relayout(old: &[(i32, i32, i32, i32)], sizes: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut positions: Vec<(i32, i32)> = old.iter().map(|r| (r.0, r.1)).collect();
    for (j, (&(x, y, width, height), &(new_width, new_height))) in old.iter().zip(sizes).enumerate()
    {
        let (right, bottom) = (x + width, y + height);
        for (i, other) in old.iter().enumerate() {
            if i == j {
                continue;
            }
            if other.0 >= right {
                positions[i].0 += new_width - width;
            }
            if other.1 >= bottom {
                positions[i].1 += new_height - height;
            }
        }
    }
    let min_x = positions.iter().map(|p| p.0).min().unwrap_or(0);
    let min_y = positions.iter().map(|p| p.1).min().unwrap_or(0);
    positions
        .into_iter()
        .map(|(x, y)| (x - min_x, y - min_y))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relayout_keeps_rows_and_columns_joined() {
        // Three in a row; the middle one grows by 100.
        let row = [(0, 0, 100, 50), (100, 0, 100, 50), (200, 0, 100, 50)];
        let moved = relayout(&row, &[(100, 50), (200, 50), (100, 50)]);
        assert_eq!(moved, vec![(0, 0), (100, 0), (300, 0)]);
        // One above another; the top one shrinks.
        let column = [(0, 0, 100, 80), (0, 80, 100, 50)];
        assert_eq!(
            relayout(&column, &[(100, 40), (100, 50)]),
            vec![(0, 0), (0, 40)]
        );
        // Positions start at 0, 0 again after a move to the left.
        let left = [(0, 0, 100, 50), (-100, 0, 100, 50)];
        let moved = relayout(&left, &[(100, 50), (50, 50)]);
        assert_eq!(moved, vec![(50, 0), (0, 0)]);
    }
}
