//! The legacy Java command-context syntax used by `/rg flag` and `/rg flags`.
//!
//! A greedy host argument is intentional: Brigadier's quotable strings reject
//! punctuation in world/flag names and cannot express switches in any position.

#[derive(Debug, Default, PartialEq)]
pub struct FlagArgs {
    pub world: Option<String>,
    pub id: Option<String>,
    pub flag: Option<String>,
    pub value: Option<String>,
    pub group: Option<String>,
    pub page: Option<i64>,
    pub empty: bool,
}

impl FlagArgs {
    pub fn parse(input: &str, listing: bool) -> Result<Self, String> {
        let words = words(input);
        let mut result = Self::default();
        let mut positional = Vec::new();
        let mut index = 0;
        while index < words.len() {
            let (word, start) = &words[index];
            index += 1;
            if !is_switch(word, &input[*start..]) {
                positional.push((word.clone(), *start));
                continue;
            }
            for switch in word[1..].chars() {
                let value_switch = if listing {
                    matches!(switch, 'p' | 'w')
                } else {
                    matches!(switch, 'g' | 'w' | 'h')
                };
                if value_switch {
                    let value = words
                        .get(index)
                        .ok_or_else(|| format!("No value specified for the '-{switch}' flag."))?
                        .0
                        .clone();
                    index += 1;
                    let slot = match switch {
                        'w' => &mut result.world,
                        'g' => &mut result.group,
                        'p' | 'h' => {
                            if result.page.is_some() {
                                return Err(format!("Value flag '{switch}' already given"));
                            }
                            result.page = Some(
                                value
                                    .parse::<i32>()
                                    .map(i64::from)
                                    .map_err(|_| format!("Not a number: {value}"))?,
                            );
                            continue;
                        }
                        _ => unreachable!(),
                    };
                    if slot.is_some() {
                        return Err(format!("Value flag '{switch}' already given"));
                    }
                    *slot = Some(value);
                } else if !listing && switch == 'e' {
                    result.empty = true;
                } else {
                    return Err(format!("Unknown flag: {switch}"));
                }
            }
        }
        if listing {
            if positional.len() > 2 {
                return Err("[-p <page>] [id]".to_string());
            }
        } else if positional.len() < 2 {
            return Err("<id> <flag> [-w world] [-g group] [value]".to_string());
        }
        result.id = positional.first().map(|(s, _)| s.clone());
        if !listing {
            result.flag = positional.get(1).map(|(s, _)| s.clone());
            // CommandContext#getJoinedStrings retains the original tail, including
            // spacing, quotes and any switches placed after the start of the value.
            result.value = positional
                .get(2)
                .map(|(_, start)| input[*start..].to_string());
            if result.empty {
                if result.value.is_some() {
                    return Err("You cannot use -e(mpty) with a flag value.".to_string());
                }
                result.value = Some(String::new());
            }
        }
        Ok(result)
    }
}

#[derive(Debug, PartialEq)]
pub enum Completion {
    Region,
    Flag,
    World,
    Group,
    Value(String),
    None,
}

pub fn completion(input: &str, listing: bool) -> (usize, Completion) {
    let tokens = words(input);
    let start = if input.ends_with(' ') {
        input.len()
    } else {
        tokens.last().map_or(0, |(_, start)| *start)
    };
    let mut positional = Vec::new();
    let mut pending = None;
    for (word, offset) in tokens.iter().filter(|(_, offset)| *offset < start) {
        if pending.take().is_some() {
            continue;
        }
        if is_switch(word, &input[*offset..]) {
            pending = word[1..].chars().find(|c| {
                if listing {
                    matches!(c, 'w' | 'p')
                } else {
                    matches!(c, 'w' | 'g' | 'h')
                }
            });
        } else {
            positional.push(word.as_str());
        }
    }
    let target = match pending {
        Some('w') => Completion::World,
        Some('g') => Completion::Group,
        Some(_) => Completion::None,
        None if positional.is_empty() => Completion::Region,
        None if listing => Completion::None,
        None if positional.len() == 1 => Completion::Flag,
        None => Completion::Value(positional[1].to_string()),
    };
    (start, target)
}

fn is_switch(word: &str, original: &str) -> bool {
    // A quoted region ID such as "-market" is not a switch.
    !original.starts_with(['\'', '"'])
        && word.starts_with('-')
        && word.len() > 1
        && word[1..]
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == '?')
}

fn words(input: &str) -> Vec<(String, usize)> {
    let raw: Vec<_> = input
        .split(' ')
        .scan(0usize, |offset, word| {
            let start = *offset;
            *offset += word.len() + 1;
            Some((word, start))
        })
        .collect();
    let mut words = Vec::new();
    let mut index = 0;
    while index < raw.len() {
        let (word, start) = raw[index];
        index += 1;
        if word.is_empty() {
            continue;
        }
        let quote = word.chars().next().unwrap();
        if matches!(quote, '\'' | '"')
            && let Some(end) =
                (index - 1..raw.len()).find(|i| raw[*i].0.len() > 1 && raw[*i].0.ends_with(quote))
        {
            let last = raw[end].1 + raw[end].0.len();
            let value = &input[start + 1..last - 1];
            if !value.is_empty() {
                words.push((value.to_string(), start));
            }
            index = end + 1;
            continue;
        }
        words.push((word.to_string(), start));
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_region_id_starting_with_a_dash_is_not_a_switch() {
        let args = FlagArgs::parse("-w \"world\" \"-market\"", true).unwrap();
        assert_eq!(args.world.as_deref(), Some("world"));
        assert_eq!(args.id.as_deref(), Some("-market"));
    }

    #[test]
    fn java_helper_commands_keep_world_page_and_the_full_text_value() {
        let parsed = FlagArgs::parse(
            "-w \"minecraft:overworld\" -h 4 spawn greeting Hello  &aWorld!",
            false,
        )
        .unwrap();
        assert_eq!(parsed.world.as_deref(), Some("minecraft:overworld"));
        assert_eq!(parsed.page, Some(4));
        assert_eq!(parsed.id.as_deref(), Some("spawn"));
        assert_eq!(parsed.flag.as_deref(), Some("greeting"));
        assert_eq!(parsed.value.as_deref(), Some("Hello  &aWorld!"));
        assert_eq!(
            FlagArgs::parse("-w 'other world' -p 3 spawn", true)
                .unwrap()
                .page,
            Some(3)
        );
    }

    #[test]
    fn unset_empty_and_group_only_are_distinct() {
        assert_eq!(
            FlagArgs::parse("spawn greeting", false).unwrap().value,
            None
        );
        assert_eq!(
            FlagArgs::parse("-e spawn greeting", false)
                .unwrap()
                .value
                .as_deref(),
            Some("")
        );
        let group = FlagArgs::parse("spawn greeting -g nonmembers", false).unwrap();
        assert_eq!(group.group.as_deref(), Some("nonmembers"));
        assert_eq!(group.value, None);
        assert!(FlagArgs::parse("spawn greeting -e hello", false).is_err());
    }

    #[test]
    fn switches_can_follow_the_id_but_joined_values_match_javas_original_tail() {
        let parsed = FlagArgs::parse("spawn -w world -h 2 pvp deny", false).unwrap();
        assert_eq!(parsed.value.as_deref(), Some("deny"));
        assert_eq!(
            FlagArgs::parse("spawn greeting \"hello world\"", false)
                .unwrap()
                .value
                .as_deref(),
            Some("\"hello world\"")
        );
        assert_eq!(
            FlagArgs::parse("spawn pvp deny -h 2", false)
                .unwrap()
                .value
                .as_deref(),
            Some("deny -h 2")
        );
        assert!(FlagArgs::parse("-p", true).is_err());
        assert!(FlagArgs::parse("-p 1 -p 2 spawn", true).is_err());
        assert!(FlagArgs::parse("-h nope spawn pvp deny", false).is_err());
        assert_eq!(
            FlagArgs::parse("spawn heal-amount -5", false)
                .unwrap()
                .value
                .as_deref(),
            Some("-5")
        );
    }

    #[test]
    fn completion_replaces_only_the_current_argument_after_switches() {
        let input = "-w \"other world\" -h 5 spawn greet";
        let (offset, target) = completion(input, false);
        assert_eq!(&input[offset..], "greet");
        assert_eq!(target, Completion::Flag);
        assert_eq!(completion("spawn ", false).1, Completion::Flag);
        assert_eq!(completion("-p 2 sp", true).1, Completion::Region);
        assert_eq!(completion("-w ", true).1, Completion::World);
        assert_eq!(
            completion("spawn pvp ", false).1,
            Completion::Value("pvp".to_string())
        );
        assert_eq!(completion("-g ", false).1, Completion::Group);
    }
}
