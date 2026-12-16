//! Line diff (Myers' O(ND) algorithm) for comparing two text files side by
//! side. Written here to avoid a dependency.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// Same line: index in a, index in b.
    Equal(usize, usize),
    /// Only in a.
    Delete(usize),
    /// Only in b.
    Insert(usize),
}

/// Shortest edit script from `a` to `b`. `max_d` caps the work: when the
/// files differ by more edits than that, returns None.
pub fn diff<T: PartialEq>(a: &[T], b: &[T], max_d: usize) -> Option<Vec<Op>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let limit = max.min(max_d);
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found = false;
    'outer: for d in 0..=limit as isize {
        // Keep only diagonals -d..=d: memory grows with the edits, not
        // with the file length.
        trace.push(v[(off - d) as usize..=(off + d) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let idx = (k + off) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                found = true;
                break 'outer;
            }
            k += 2;
        }
    }
    if !found {
        return None;
    }
    // Walk back through the trace.
    let mut ops = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (0..trace.len() as isize).rev() {
        let v = &trace[d as usize];
        let at = |k: isize| v[(k + d) as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && at(k - 1) < at(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = if d == 0 { 0 } else { at(prev_k) };
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            ops.push(Op::Equal(x as usize, y as usize));
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                ops.push(Op::Insert(y as usize));
            } else {
                x -= 1;
                ops.push(Op::Delete(x as usize));
            }
        }
        x = prev_x;
        y = prev_y;
    }
    ops.reverse();
    Some(ops)
}

/// One row of the side-by-side view: left and right line numbers (None =
/// blank), and whether the row differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub changed: bool,
}

/// Pair up runs of deletions and insertions so changed lines sit side by
/// side.
pub fn side_by_side(ops: &[Op]) -> Vec<Row> {
    let mut rows = Vec::with_capacity(ops.len());
    let mut i = 0;
    while i < ops.len() {
        match ops[i] {
            Op::Equal(a, b) => {
                rows.push(Row {
                    left: Some(a),
                    right: Some(b),
                    changed: false,
                });
                i += 1;
            }
            _ => {
                let mut dels = Vec::new();
                let mut ins = Vec::new();
                while i < ops.len() && !matches!(ops[i], Op::Equal(..)) {
                    match ops[i] {
                        Op::Delete(a) => dels.push(a),
                        Op::Insert(b) => ins.push(b),
                        Op::Equal(..) => {}
                    }
                    i += 1;
                }
                for k in 0..dels.len().max(ins.len()) {
                    rows.push(Row {
                        left: dels.get(k).copied(),
                        right: ins.get(k).copied(),
                        changed: true,
                    });
                }
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(a: &[&str], b: &[&str], ops: &[Op]) -> Vec<String> {
        // Rebuild b from the script to check it.
        let mut out = Vec::new();
        for op in ops {
            match *op {
                Op::Equal(i, _) => out.push(a[i].to_string()),
                Op::Insert(j) => out.push(b[j].to_string()),
                Op::Delete(_) => {}
            }
        }
        out
    }

    #[test]
    fn small_edits() {
        let a = ["a", "b", "c", "d", "e"];
        let b = ["a", "c", "d", "x", "e", "f"];
        let ops = diff(&a, &b, 100).unwrap();
        assert_eq!(apply(&a, &b, &ops), b.to_vec());
        let edits = ops.iter().filter(|o| !matches!(o, Op::Equal(..))).count();
        assert_eq!(edits, 3, "delete b, insert x, insert f");
        let rows = side_by_side(&ops);
        assert!(
            rows.iter()
                .any(|r| r.changed && r.left.is_some() && r.right.is_none())
        );
    }

    #[test]
    fn edge_cases() {
        let e: [&str; 0] = [];
        assert_eq!(diff(&e, &e, 10), Some(vec![]));
        let a = ["x", "y"];
        assert_eq!(diff(&a, &e, 10).unwrap().len(), 2);
        assert_eq!(
            diff(&e, &a, 10).unwrap(),
            vec![Op::Insert(0), Op::Insert(1)]
        );
        assert_eq!(diff(&a, &a, 0).unwrap().len(), 2);
        // Too different for the cap.
        let big_a: Vec<String> = (0..50).map(|i| i.to_string()).collect();
        let big_b: Vec<String> = (100..150).map(|i| i.to_string()).collect();
        assert_eq!(diff(&big_a, &big_b, 10), None);
    }

    #[test]
    fn random_roundtrips() {
        let mut seed = 7u32;
        let mut r = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % 4
        };
        for _ in 0..200 {
            let a: Vec<String> = (0..20).map(|_| r().to_string()).collect();
            let b: Vec<String> = (0..17).map(|_| r().to_string()).collect();
            let ar: Vec<&str> = a.iter().map(String::as_str).collect();
            let br: Vec<&str> = b.iter().map(String::as_str).collect();
            let ops = diff(&ar, &br, 1000).unwrap();
            assert_eq!(apply(&ar, &br, &ops), b);
        }
    }
}
