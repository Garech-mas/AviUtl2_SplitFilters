use std::collections::HashSet;

#[derive(Clone, Copy)]
pub struct FrameRange {
    pub start: usize,
    pub end: usize,
}

pub fn overlaps(left: FrameRange, right: FrameRange) -> bool {
    left.start <= right.end && right.start <= left.end
}

pub fn first_free_layer(
    start_layer: usize,
    target: FrameRange,
    occupied: impl IntoIterator<Item = (usize, FrameRange)>,
) -> usize {
    // 対象範囲と重なるレイヤーを除外し、start_layer から空きを探す
    let blocked = occupied
        .into_iter()
        .filter(|(_, range)| overlaps(*range, target))
        .map(|(layer, _)| layer)
        .collect::<HashSet<_>>();
    let mut layer = start_layer;
    while blocked.contains(&layer) {
        layer += 1;
    }
    layer
}
