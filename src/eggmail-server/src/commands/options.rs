pub(super) fn take_word(arguments: &mut Vec<String>, words: &[&'static str]) -> Option<&'static str> {
    let first = arguments.first()?;
    let word = words.iter().copied().find(|word| first == word)?;
    arguments.remove(0);
    Some(word)
}

pub(super) fn take_flag(arguments: &mut Vec<String>, flag: &str) -> bool {
    let before = arguments.len();
    arguments.retain(|argument| argument != flag);
    arguments.len() < before
}

pub(super) fn take_value(arguments: &mut Vec<String>, option: &str) -> Option<String> {
    take_each(arguments, option).pop().flatten()
}

pub(super) fn take_values(arguments: &mut Vec<String>, option: &str) -> Vec<String> {
    take_each(arguments, option).into_iter().flatten().collect()
}

fn take_each(arguments: &mut Vec<String>, option: &str) -> Vec<Option<String>> {
    let value_in = |argument: &str| Some(argument.strip_prefix(option)?.strip_prefix('=')?.to_owned());
    let mut taken = Vec::new();
    while let Some(position) =
        arguments.iter().position(|argument| argument == option || value_in(argument).is_some())
    {
        let argument = arguments.remove(position);
        let next_is_value = arguments.get(position).is_some_and(|next| !next.starts_with("--"));
        taken.push(value_in(&argument).or_else(|| next_is_value.then(|| arguments.remove(position))));
    }

    taken
}

#[cfg(test)]
mod tests;
