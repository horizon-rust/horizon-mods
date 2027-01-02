//! Chat lines with `&` colour codes.

use mod_api::Text;

/// The colour a `&` code names.
fn colour(code: char) -> Option<&'static str> {
    const COLOURS: [&str; 16] = [
        "black",
        "dark_blue",
        "dark_green",
        "dark_aqua",
        "dark_red",
        "dark_purple",
        "gold",
        "gray",
        "dark_gray",
        "blue",
        "green",
        "aqua",
        "red",
        "light_purple",
        "yellow",
        "white",
    ];
    code.to_digit(16).map(|i| COLOURS[i as usize])
}

/// A line's pieces, each with the colour before it.
fn runs(line: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let (mut current, mut piece) = ("white", String::new());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&'
            && let Some(next) = chars.peek().copied().and_then(colour)
        {
            chars.next();
            if !piece.is_empty() {
                out.push((current, std::mem::take(&mut piece)));
            }
            current = next;
            continue;
        }
        piece.push(c);
    }
    if !piece.is_empty() {
        out.push((current, piece));
    }
    out
}

/// One chat line.
pub fn text(line: &str) -> Text {
    let mut root = Text::literal("");
    for (colour, piece) in runs(line) {
        let mut child = Text::literal(piece);
        child.style.color = Some(colour.to_owned());
        root = root.append(child);
    }
    root
}
