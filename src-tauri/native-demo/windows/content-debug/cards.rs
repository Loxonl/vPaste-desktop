pub const CARDS: [&str; 3] = [
    "   Hello  vPaste   ",
    "Apple\nPear\nApple\nKiwi\nPear\n",
    "春天\n\n\n夏天\n\n\n秋天  ",
];
pub const IDS: [&str; 3] = ["local.trim", "example.dedupe", "example.blanklines"];

pub fn applicable(card: usize, tool: usize) -> bool {
    CARDS.get(card).is_some_and(|text| fits(text, tool))
}
pub fn fits(text: &str, tool: usize) -> bool {
    match tool {
        0 => text.trim() != text,
        1 => text
            .lines()
            .enumerate()
            .any(|(i, line)| !line.is_empty() && text.lines().take(i).any(|s| s == line)),
        2 => text.contains("\n\n\n"),
        _ => false,
    }
}
