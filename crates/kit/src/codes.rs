//! Login codes in a message: the one-time number a bank or an app sends to sign in.

/// Words that say a number beside them is a code. The Greek ones are matched by how they start.
const WORDS: [&str; 14] = ["code", "codes", "otp", "passcode", "password", "pin", "verification", "verify", "login", "2fa", "κωδικ", "kodiko", "kwdiko", "επαλήθευσ"];
const PHRASES: [&str; 5] = ["one-time", "one time", "sign in", "sign-in", "log in"];
/// Before "code", these make it a code of another kind.
const OTHER_KINDS: [&str; 13] = ["promo", "discount", "coupon", "voucher", "gift", "postal", "post", "zip", "area", "country", "error", "booking", "tracking"];
/// A number after one of these is something else.
const OTHER_NUMBERS: [&str; 10] = ["ending", "order", "card", "account", "acct", "invoice", "tracking", "booking", "tel", "call"];
const MONEY: [&str; 8] = ["€", "$", "£", "eur", "usd", "gbp", "ευρώ", "ευρω"];
/// How many words may lie between a number and the word that names it.
const NEAR: usize = 8;

fn trimmed(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '€' | '$' | '£' | '+' | '#'))
}

fn digits(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit())
}

fn money(word: &str) -> bool {
    MONEY.iter().any(|m| word.eq_ignore_ascii_case(m) || (m.chars().count() == 1 && word.contains(m)))
}

/// The last word of a web code's "@example.com #123456", which names itself.
fn bound(words: &[&str]) -> Option<String> {
    words.windows(2).find_map(|w| {
        let code = w[1].strip_prefix('#')?.trim_end_matches('.');
        (w[0].starts_with('@') && w[0].contains('.') && (4..=10).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| code.to_string())
    })
}

/// The login code in `text`, as it should be typed: no spaces, dashes or "G-" in front.
pub fn login_code(text: &str) -> Option<String> {
    // Greek and full-width colons part a word from its number as a space does.
    let raw: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == ':' || c == '：').filter(|w| !w.is_empty()).collect();
    if let Some(code) = bound(&raw) {
        return Some(code);
    }
    let words: Vec<&str> = raw.iter().map(|w| trimmed(w)).filter(|w| !w.is_empty()).collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();

    let mut keys: Vec<usize> = Vec::new();
    for (i, w) in lower.iter().enumerate() {
        let named = WORDS.iter().any(|k| if k.is_ascii() { w == k } else { w.starts_with(k) }) || w.starts_with("kodiko") || w.starts_with("kwdiko");
        let phrase = PHRASES.iter().any(|p| w == p || lower.get(i + 1).is_some_and(|next| format!("{w} {next}") == *p));
        let other = i > 0 && OTHER_KINDS.contains(&lower[i - 1].as_str()) || lower.get(i + 1).is_some_and(|n| n.starts_with("έκπτωσ") || n.starts_with("ekptwsh"));
        if (named || phrase) && !other {
            keys.push(i);
        }
    }

    let mut found: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let at = i;
        i += 1;
        let mut word = words[at];
        // "G-123456" and the like: the letters say who sent it.
        if let Some((head, tail)) = word.split_once('-')
            && (1..=3).contains(&head.len())
            && head.bytes().all(|b| b.is_ascii_uppercase())
            && digits(tail)
        {
            word = tail;
        }
        let mut code = word.to_string();
        if let Some((a, b)) = word.split_once('-')
            && a.len() == b.len()
            && matches!(a.len(), 3 | 4)
            && digits(a)
            && digits(b)
        {
            code = format!("{a}{b}");
        } else if word.len() == 3 && digits(word) && words.get(i).is_some_and(|n| n.len() == 3 && digits(n)) {
            code.push_str(words[i]);
            i += 1;
        }
        let number = (4..=8).contains(&code.len()) && digits(&code);
        // Letters and digits together count only straight after "code" or "code is".
        let mixed = (5..=8).contains(&code.len())
            && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && code.bytes().any(|b| b.is_ascii_digit())
            && code.bytes().any(|b| b.is_ascii_uppercase())
            && keys.iter().any(|&k| k + 1 == at || k + 2 == at && matches!(lower[k + 1].as_str(), "is" | "είναι"));
        if !number && !mixed {
            continue;
        }
        let before = at.checked_sub(1).map(|b| lower[b].as_str()).unwrap_or_default();
        if OTHER_NUMBERS.contains(&before) || money(before) || words.get(i).is_some_and(|n| money(n)) {
            continue;
        }
        let Some(far) = keys.iter().map(|&k| k.abs_diff(at)).min().filter(|&d| d <= NEAR) else { continue };
        // A year is a code only when it is named as one.
        let year = code.len() == 4 && (code.starts_with("19") || code.starts_with("20"));
        if year && !keys.iter().any(|&k| k + 1 == at || k + 2 == at) {
            continue;
        }
        found.push((far, at, code));
    }
    found.into_iter().min_by_key(|(far, at, _)| (*far, *at)).map(|(_, _, code)| code)
}

#[cfg(test)]
mod tests {
    use super::login_code;

    #[test]
    fn codes_as_banks_and_apps_send_them() {
        for (text, code) in [
            ("Your verification code is 482913.", "482913"),
            ("123456 is your Instagram code. Don't share it.", "123456"),
            ("G-778204 is your Google verification code.", "778204"),
            ("Use 123 456 to verify your phone", "123456"),
            ("Your Apple Account code is: 120-394", "120394"),
            ("Your OTP: 9381", "9381"),
            ("Ο κωδικός σας είναι 55012. Μην τον δώσετε σε κανέναν.", "55012"),
            ("O kwdikos sas einai 661204", "661204"),
            ("Purchase of 49,90 EUR with card ending 4411. One-time code: 730015", "730015"),
            ("Εισάγετε τον κωδικό 4419 για σύνδεση", "4419"),
            ("Your code is A7K9Q2", "A7K9Q2"),
            ("Your PIN is 2024", "2024"),
            ("Sign in to Example.\n\n@example.com #482113", "482113"),
        ] {
            assert_eq!(login_code(text).as_deref(), Some(code), "{text}");
        }
    }

    #[test]
    fn other_numbers_are_left_alone() {
        for text in [
            "Dinner at 2030, bring the 1500 we talked about",
            "Your order 88213 has shipped",
            "Use promo code 5000 for money off",
            "Κωδικός έκπτωσης 2500",
            "You were charged €1500 on your card ending 4411",
            "Call 2101234567 to verify your account",
            "Your code will arrive shortly. Copyright 2027",
            "Send me the code when you can",
            "Meet at 14:00, gate 2210",
        ] {
            assert_eq!(login_code(text), None, "{text}");
        }
    }
}
