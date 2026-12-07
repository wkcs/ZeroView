//! 大文档虚拟滚动高度索引（基于 Fenwick Tree / 树状数组）。
//!
//! 当文档包含数万乃至数十万个 Markdown 块时，每次实际布局测高修正后的前缀和更新
//! 若用线性 `Vec<f32>` 会退化为 O(N) 扫描。本模块将单点高度修正、块顶部坐标查询
//! 以及视口可见块窗口定位全部优化为 O(log N)，同时内部使用 `f64` 累加消除大文档
//! 连续 `f32` 求和带来的像素漂移。

#[derive(Debug, Default, Clone)]
pub struct VirtualHeightIndex {
    heights: Vec<f32>,
    /// 1-indexed 树状数组，内部采用 f64 保持超长文档累加精度。
    bit: Vec<f64>,
    total_height: f64,
    top_pad: f32,
}

impl VirtualHeightIndex {
    /// 以全新高度数组 O(N) 线性重建索引树。
    pub fn rebuild(&mut self, mut heights: Vec<f32>, top_pad: f32) {
        let n = heights.len();
        self.bit.clear();
        self.bit.resize(n + 1, 0.0);
        let mut total = 0.0f64;

        for (i, h) in heights.iter_mut().enumerate() {
            let clamped = (*h).max(1.0);
            *h = clamped;
            let val = f64::from(clamped);
            self.bit[i + 1] += val;
            total += val;
            let parent = (i + 1) + ((i + 1) & (i + 1).wrapping_neg());
            if parent <= n {
                self.bit[parent] += self.bit[i + 1];
            }
        }

        self.heights = heights;
        self.total_height = total;
        self.top_pad = top_pad;
    }

    #[inline]
    pub fn set_top_pad(&mut self, top_pad: f32) {
        self.top_pad = top_pad;
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.heights.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    #[inline]
    pub fn height_of(&self, block_ix: usize) -> f32 {
        self.heights.get(block_ix).copied().unwrap_or(40.0)
    }

    #[inline]
    pub fn content_height(&self) -> f32 {
        self.top_pad + self.total_height as f32
    }

    /// 返回第 `block_ix` 块的内容顶部坐标（含 `top_pad`），复杂度 O(log N)。
    pub fn top_of(&self, block_ix: usize) -> f32 {
        if block_ix >= self.heights.len() {
            return self.content_height();
        }
        self.top_pad + self.prefix_sum(block_ix) as f32
    }

    /// 单点更新第 `block_ix` 块的实际测高，复杂度 O(log N)。
    pub fn set_height(&mut self, block_ix: usize, height: f32) {
        let Some(slot) = self.heights.get_mut(block_ix) else {
            return;
        };
        let clamped = height.max(1.0);
        let delta = f64::from(clamped) - f64::from(*slot);
        if delta == 0.0 {
            return;
        }
        *slot = clamped;
        self.total_height += delta;

        let n = self.heights.len();
        let mut idx = block_ix + 1;
        while idx <= n {
            self.bit[idx] += delta;
            idx += idx.isolate_lowest_one();
        }
    }

    /// 返回与 `[win_top, win_bottom]` 相交的块索引半开区间 `[first, last)`，复杂度 O(log N)。
    pub fn block_window(&self, win_top: f32, win_bottom: f32) -> (usize, usize) {
        let n = self.heights.len();
        if n == 0 {
            return (0, 0);
        }

        let first = if win_top < self.top_pad {
            0
        } else {
            let target = f64::from(win_top) - f64::from(self.top_pad);
            self.max_prefix_le(target).min(n - 1)
        };

        let raw_last = if win_bottom <= self.top_pad {
            0
        } else {
            let target = f64::from(win_bottom) - f64::from(self.top_pad);
            self.max_prefix_lt(target) + 1
        };
        let last = raw_last.clamp(first + 1, n);
        (first, last)
    }

    /// 前 `count` 项之和（即 `heights[0..count]` 求和），复杂度 O(log N)。
    fn prefix_sum(&self, count: usize) -> f64 {
        let mut idx = count.min(self.heights.len());
        let mut acc = 0.0f64;
        while idx > 0 {
            acc += self.bit[idx];
            idx -= idx.isolate_lowest_one();
        }
        acc
    }

    /// 二进制倍增：返回最大的 `idx in 0..=n`，满足 `prefix_sum(idx) <= target`。
    fn max_prefix_le(&self, target: f64) -> usize {
        let n = self.heights.len();
        let mut idx = 0usize;
        let mut acc = 0.0f64;
        let mut step = highest_power_of_two_leq(n);
        while step > 0 {
            let next = idx + step;
            if next <= n && acc + self.bit[next] <= target {
                idx = next;
                acc += self.bit[next];
            }
            step >>= 1;
        }
        idx
    }

    /// 二进制倍增：返回最大的 `idx in 0..=n`，满足 `prefix_sum(idx) < target`（调用方需保证 `target > 0`）。
    fn max_prefix_lt(&self, target: f64) -> usize {
        let n = self.heights.len();
        let mut idx = 0usize;
        let mut acc = 0.0f64;
        let mut step = highest_power_of_two_leq(n);
        while step > 0 {
            let next = idx + step;
            if next <= n && acc + self.bit[next] < target {
                idx = next;
                acc += self.bit[next];
            }
            step >>= 1;
        }
        idx
    }
}

#[inline]
fn highest_power_of_two_leq(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        1usize << (usize::BITS - 1 - n.leading_zeros())
    }
}

#[cfg(test)]
mod tests {
    use super::VirtualHeightIndex;

    fn naive_tops(heights: &[f32], top_pad: f32) -> Vec<f64> {
        let mut tops = Vec::with_capacity(heights.len() + 1);
        let mut acc = f64::from(top_pad);
        tops.push(acc);
        for &h in heights {
            acc += f64::from(h.max(1.0));
            tops.push(acc);
        }
        tops
    }

    fn naive_window(tops: &[f64], n: usize, win_top: f32, win_bottom: f32) -> (usize, usize) {
        if n == 0 {
            return (0, 0);
        }
        let wt = f64::from(win_top);
        let wb = f64::from(win_bottom);
        let first = tops
            .partition_point(|&t| t <= wt)
            .saturating_sub(1)
            .min(n - 1);
        let last = tops.partition_point(|&t| t < wb).clamp(first + 1, n);
        (first, last)
    }

    #[test]
    fn fenwick_matches_naive_prefix_across_updates_and_queries() {
        let mut heights = vec![
            24.0, 48.0, 120.0, 18.0, 36.5, 92.25, 16.0, 200.0, 44.0, 31.0,
        ];
        let top_pad = 32.0;
        let mut index = VirtualHeightIndex::default();
        index.rebuild(heights.clone(), top_pad);

        // 模拟多次单点高度修正（含放大与缩小）
        let updates = [(0, 30.0), (4, 88.5), (9, 15.0), (2, 420.0), (5, 0.25)];
        for (ix, h) in updates {
            index.set_height(ix, h);
            heights[ix] = h.max(1.0);

            let tops = naive_tops(&heights, top_pad);
            assert!((f64::from(index.content_height()) - *tops.last().unwrap()).abs() < 1e-3);
            for (k, &expected_top) in tops.iter().enumerate() {
                assert!(
                    (f64::from(index.top_of(k)) - expected_top).abs() < 1e-3,
                    "top_of({k}) mismatch: got {}, expected {}",
                    index.top_of(k),
                    expected_top
                );
            }

            for wt in [-50.0, 0.0, 31.5, 32.0, 62.0, 150.0, 520.0, 2000.0] {
                for wb in [wt + 10.0, wt + 180.0, wt + 800.0] {
                    assert_eq!(
                        index.block_window(wt, wb),
                        naive_window(&tops, heights.len(), wt, wb),
                        "window({wt}, {wb}) mismatch"
                    );
                }
            }
        }
    }

    #[test]
    fn fenwick_scales_to_ten_thousand_blocks() {
        let n = 10_000usize;
        let mut heights: Vec<f32> = (0..n).map(|i| 20.0 + ((i * 7) % 130) as f32).collect();
        let top_pad = 260.0;
        let mut index = VirtualHeightIndex::default();
        index.rebuild(heights.clone(), top_pad);

        for i in (0..n).step_by(37) {
            let new_h = 35.0 + (i % 90) as f32;
            index.set_height(i, new_h);
            heights[i] = new_h;
        }
        let tops = naive_tops(&heights, top_pad);
        assert_eq!(index.len(), n);
        assert!((f64::from(index.content_height()) - *tops.last().unwrap()).abs() < 1e-2);
        for probe in [0, 1, 511, 4096, 9999, 10_000] {
            assert!((f64::from(index.top_of(probe)) - tops[probe]).abs() < 1e-2);
        }
        for &(wt, wb) in &[
            (0.0, 900.0),
            (25_000.0, 26_200.0),
            (400_000.0, 401_500.0),
            (999_999.0, 1_000_999.0),
        ] {
            assert_eq!(index.block_window(wt, wb), naive_window(&tops, n, wt, wb));
        }
    }

    #[test]
    fn empty_index_behaves_safely() {
        let index = VirtualHeightIndex::default();
        assert!(index.is_empty());
        assert_eq!(index.block_window(0.0, 500.0), (0, 0));
        assert_eq!(index.top_of(0), 0.0);
        assert_eq!(index.height_of(0), 40.0);
    }
}
