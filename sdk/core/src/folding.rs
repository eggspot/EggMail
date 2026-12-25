use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

pub fn folded(text: &str) -> String {
    let letters = text.nfkd().filter(|letter| !is_combining_mark(*letter)).flat_map(char::to_lowercase);
    letters.map(|letter| if letter == 'đ' { 'd' } else { letter }).collect()
}

pub fn like_pattern(word: &str) -> String {
    let mut pattern = String::from("%");
    for letter in folded(word).chars() {
        if matches!(letter, '%' | '_' | '\\') {
            pattern.push('\\');
        }

        pattern.push(letter);
    }

    pattern.push('%');
    pattern
}
