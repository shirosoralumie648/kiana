//! Shared edit distance for command and keybinding suggestions.

/// Compare a lowercased query with a candidate, folding ASCII case and
/// treating each Unicode scalar as one edit. Space is linear in query length.
pub fn edit_distance(id: &[char], candidate: &str) -> usize {
    let mut distances: Vec<usize> = (0..=id.len()).collect();
    for (row, ch) in candidate.chars().enumerate() {
        let mut diagonal = distances[0];
        distances[0] = row + 1;
        for (column, from) in id.iter().enumerate() {
            let above = distances[column + 1];
            distances[column + 1] = (1 + above.min(distances[column]))
                .min(diagonal + usize::from(*from != ch.to_ascii_lowercase()));
            diagonal = above;
        }
    }
    distances[id.len()]
}
