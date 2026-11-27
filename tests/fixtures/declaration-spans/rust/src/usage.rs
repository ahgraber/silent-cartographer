use crate::model::{Describe, Flag, Matcher, P, Pair, Settings, GREETING, LIMIT, TABLE};

pub fn describe(settings: &Settings<'_>, matcher: &Matcher) -> String {
    let p = P { x: 1, y: 2 };
    let pair = Pair(p.x, p.y);
    let flag = Flag::On;
    let base = match matcher {
        Matcher::Everything => 0,
        Matcher::Regex(text) | Matcher::Literal(text) => text.len(),
        Matcher::Suffix { suffix } => suffix.len(),
        Matcher::Detailed { flags, .. } => usize::from(*flags),
    };
    let on = matches!(flag, Flag::On);
    format!(
        "{} {} {} {} {} {} {} {}",
        settings.describe(),
        settings.hidden,
        settings.depth,
        pair.0,
        LIMIT,
        GREETING,
        TABLE[0],
        base + usize::from(on),
    )
}
