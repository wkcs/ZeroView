//! 常用 GitHub / Typora Emoji 短码表与零分配查表替换工具。
//!
//! 静态字典按 ASCII 字节序严格递增排列，查表采用二分搜索 `O(log N)` 且零堆分配。

use std::borrow::Cow;

/// 按短码 ASCII 字典序严格递增排列的常用 Emoji 映射表。
const EMOJI_SHORTCODES: &[(&str, &str)] = &[
    ("+1", "👍"),
    ("-1", "👎"),
    ("100", "💯"),
    ("1234", "🔢"),
    ("alarm_clock", "⏰"),
    ("alien", "👽"),
    ("anchor", "⚓"),
    ("angel", "👼"),
    ("anger", "💢"),
    ("angry", "😠"),
    ("apple", "🍎"),
    ("arrow_backward", "◀️"),
    ("arrow_down", "⬇️"),
    ("arrow_forward", "▶️"),
    ("arrow_left", "⬅️"),
    ("arrow_right", "➡️"),
    ("arrow_up", "⬆️"),
    ("art", "🎨"),
    ("astonished", "😲"),
    ("ballot_box_with_check", "☑️"),
    ("bamboo", "🎍"),
    ("banana", "🍌"),
    ("bangbang", "‼️"),
    ("bar_chart", "📊"),
    ("battery", "🔋"),
    ("bear", "🐻"),
    ("beer", "🍺"),
    ("bell", "🔔"),
    ("bento", "🍱"),
    ("bicycle", "🚲"),
    ("bird", "🐦"),
    ("birthday", "🎂"),
    ("black_circle", "⚫"),
    ("black_small_square", "▪️"),
    ("blue_book", "📘"),
    ("blue_circle", "🔵"),
    ("blush", "😊"),
    ("book", "📖"),
    ("bookmark", "🔖"),
    ("bookmark_tabs", "📑"),
    ("books", "📚"),
    ("boom", "💥"),
    ("brain", "🧠"),
    ("bread", "🍞"),
    ("briefcase", "💼"),
    ("broken_heart", "💔"),
    ("bug", "🐛"),
    ("bulb", "💡"),
    ("bust_in_silhouette", "👤"),
    ("busts_in_silhouette", "👥"),
    ("cake", "🍰"),
    ("calendar", "📆"),
    ("calling", "📲"),
    ("camera", "📷"),
    ("candy", "🍬"),
    ("car", "🚗"),
    ("card_index", "📇"),
    ("cat", "🐱"),
    ("cd", "💿"),
    ("chart_with_downwards_trend", "📉"),
    ("chart_with_upwards_trend", "📈"),
    ("checkered_flag", "🏁"),
    ("cherries", "🍒"),
    ("cherry_blossom", "🌸"),
    ("chestnut", "🌰"),
    ("chicken", "🐔"),
    ("chocolate_bar", "🍫"),
    ("christmas_tree", "🎄"),
    ("clap", "👏"),
    ("clapper", "🎬"),
    ("clipboard", "📋"),
    ("clock1", "🕐"),
    ("closed_book", "📕"),
    ("closed_lock_with_key", "🔐"),
    ("cloud", "☁️"),
    ("clubs", "♣️"),
    ("cocktail", "🍸"),
    ("coffee", "☕"),
    ("cold_sweat", "😰"),
    ("collision", "💥"),
    ("compass", "🧭"),
    ("computer", "💻"),
    ("confetti_ball", "🎊"),
    ("confounded", "😖"),
    ("confused", "😕"),
    ("construction", "🚧"),
    ("construction_worker", "👷"),
    ("cookie", "🍪"),
    ("cool", "🆒"),
    ("copyright", "©️"),
    ("crab", "🦀"),
    ("credit_card", "💳"),
    ("crossed_swords", "⚔️"),
    ("crown", "👑"),
    ("cry", "😢"),
    ("crying_cat_face", "😿"),
    ("crystal_ball", "🔮"),
    ("cupid", "💘"),
    ("curly_loop", "➰"),
    ("cyclone", "🌀"),
    ("dart", "🎯"),
    ("dash", "💨"),
    ("date", "📅"),
    ("desktop_computer", "🖥️"),
    ("diamonds", "♦️"),
    ("disappointed", "😞"),
    ("dizzy", "💫"),
    ("dizzy_face", "😵"),
    ("dog", "🐶"),
    ("dollar", "💵"),
    ("doughnut", "🍩"),
    ("dragon", "🐉"),
    ("droplet", "💧"),
    ("ear", "👂"),
    ("earth_americas", "🌎"),
    ("earth_asia", "🌏"),
    ("egg", "🥚"),
    ("electric_plug", "🔌"),
    ("email", "📧"),
    ("envelope", "✉️"),
    ("evergreen_tree", "🌲"),
    ("exclamation", "❗"),
    ("expressionless", "😑"),
    ("eyeglasses", "👓"),
    ("eyes", "👀"),
    ("facepunch", "👊"),
    ("fast_forward", "⏩"),
    ("fearful", "😨"),
    ("file_folder", "📁"),
    ("fire", "🔥"),
    ("fireworks", "🎆"),
    ("first_place_medal", "🥇"),
    ("fish", "🐟"),
    ("fist", "✊"),
    ("flags", "🎏"),
    ("flashlight", "🔦"),
    ("floppy_disk", "💾"),
    ("flushed", "😳"),
    ("folder", "📁"),
    ("fork_and_knife", "🍴"),
    ("four_leaf_clover", "🍀"),
    ("fox_face", "🦊"),
    ("free", "🆓"),
    ("fries", "🍟"),
    ("frog", "🐸"),
    ("frowning", "😦"),
    ("fuelpump", "⛽"),
    ("full_moon", "🌕"),
    ("game_die", "🎲"),
    ("gear", "⚙️"),
    ("gem", "💎"),
    ("ghost", "👻"),
    ("gift", "🎁"),
    ("globe_with_meridians", "🌐"),
    ("grapes", "🍇"),
    ("green_apple", "🍏"),
    ("green_book", "📗"),
    ("green_circle", "🟢"),
    ("green_heart", "💚"),
    ("grey_exclamation", "❕"),
    ("grey_question", "❔"),
    ("grimacing", "😬"),
    ("grin", "😁"),
    ("grinning", "😀"),
    ("guitar", "🎸"),
    ("hamburger", "🍔"),
    ("hammer", "🔨"),
    ("hammer_and_wrench", "🛠️"),
    ("hand", "✋"),
    ("handshake", "🤝"),
    ("hash", "#️⃣"),
    ("hatching_chick", "🐣"),
    ("headphones", "🎧"),
    ("heart", "❤️"),
    ("heart_eyes", "😍"),
    ("heartbeat", "💓"),
    ("heartpulse", "💗"),
    ("hearts", "♥️"),
    ("heavy_check_mark", "✔️"),
    ("heavy_division_sign", "➗"),
    ("heavy_exclamation_mark", "❗"),
    ("heavy_minus_sign", "➖"),
    ("heavy_multiplication_x", "✖️"),
    ("heavy_plus_sign", "➕"),
    ("helicopter", "🚁"),
    ("herb", "🌿"),
    ("hibiscus", "🌺"),
    ("high_brightness", "🔆"),
    ("honeybee", "🐝"),
    ("horse", "🐴"),
    ("hotsprings", "♨️"),
    ("hourglass", "⌛"),
    ("hourglass_flowing_sand", "⏳"),
    ("house", "🏠"),
    ("hugs", "🤗"),
    ("hushed", "😯"),
    ("ice_cream", "🍨"),
    ("id", "🆔"),
    ("imp", "👿"),
    ("inbox_tray", "📥"),
    ("incoming_envelope", "📨"),
    ("information_source", "ℹ️"),
    ("innocent", "😇"),
    ("interrobang", "⁉️"),
    ("iphone", "📱"),
    ("joy", "😂"),
    ("key", "🔑"),
    ("keyboard", "⌨️"),
    ("kiss", "💋"),
    ("kissing", "😗"),
    ("kissing_heart", "😘"),
    ("koala", "🐨"),
    ("label", "🏷️"),
    ("large_blue_circle", "🔵"),
    ("large_blue_diamond", "🔷"),
    ("large_orange_diamond", "🔶"),
    ("laughing", "😆"),
    ("leaves", "🍃"),
    ("ledger", "📒"),
    ("left_right_arrow", "↔️"),
    ("lemon", "🍋"),
    ("light_rail", "🚈"),
    ("link", "🔗"),
    ("lips", "👄"),
    ("lock", "🔒"),
    ("lollipop", "🍭"),
    ("loop", "➿"),
    ("loud_sound", "🔊"),
    ("loudspeaker", "📢"),
    ("love_letter", "💌"),
    ("low_brightness", "🔅"),
    ("mag", "🔍"),
    ("mag_right", "🔎"),
    ("magnet", "🧲"),
    ("mailbox", "📫"),
    ("maple_leaf", "🍁"),
    ("mask", "😷"),
    ("medal_sports", "🏅"),
    ("mega", "📣"),
    ("melon", "🍈"),
    ("memo", "📝"),
    ("microphone", "🎤"),
    ("microscope", "🔬"),
    ("milky_way", "🌌"),
    ("minidisc", "💽"),
    ("money_with_wings", "💸"),
    ("moneybag", "💰"),
    ("monkey", "🐒"),
    ("monkey_face", "🐵"),
    ("moon", "🌔"),
    ("mortar_board", "🎓"),
    ("mount_fuji", "🗻"),
    ("mouse", "🐭"),
    ("movie_camera", "🎥"),
    ("muscle", "💪"),
    ("mushroom", "🍄"),
    ("musical_note", "🎵"),
    ("mute", "🔇"),
    ("nerd_face", "🤓"),
    ("neutral_face", "😐"),
    ("new", "🆕"),
    ("new_moon", "🌑"),
    ("newspaper", "📰"),
    ("ng", "🆖"),
    ("no_bell", "🔕"),
    ("no_entry", "⛔"),
    ("no_entry_sign", "🚫"),
    ("no_good", "🙅"),
    ("no_mouth", "😶"),
    ("notes", "🎶"),
    ("nut_and_bolt", "🔩"),
    ("o", "⭕"),
    ("ocean", "🌊"),
    ("octopus", "🐙"),
    ("ok", "🆗"),
    ("ok_hand", "👌"),
    ("open_book", "📖"),
    ("open_file_folder", "📂"),
    ("open_hands", "👐"),
    ("orange_book", "📙"),
    ("orange_circle", "🟠"),
    ("outbox_tray", "📤"),
    ("owl", "🦉"),
    ("package", "📦"),
    ("page_facing_up", "📄"),
    ("page_with_curl", "📃"),
    ("pager", "📟"),
    ("palm_tree", "🌴"),
    ("panda_face", "🐼"),
    ("paperclip", "📎"),
    ("partly_sunny", "⛅"),
    ("party_popper", "🎉"),
    ("partying_face", "🥳"),
    ("paw_prints", "🐾"),
    ("peach", "🍑"),
    ("pear", "🍐"),
    ("pencil", "📝"),
    ("pencil2", "✏️"),
    ("penguin", "🐧"),
    ("pensive", "😔"),
    ("persevere", "😣"),
    ("phone", "☎️"),
    ("pig", "🐷"),
    ("pill", "💊"),
    ("pin", "📌"),
    ("pineapple", "🍍"),
    ("pizza", "🍕"),
    ("point_down", "👇"),
    ("point_left", "👈"),
    ("point_right", "👉"),
    ("point_up", "☝️"),
    ("point_up_2", "👆"),
    ("poop", "💩"),
    ("postbox", "📮"),
    ("poultry_leg", "🍗"),
    ("pound", "💷"),
    ("pray", "🙏"),
    ("printer", "🖨️"),
    ("purple_circle", "🟣"),
    ("purple_heart", "💜"),
    ("pushpin", "📌"),
    ("question", "❓"),
    ("rabbit", "🐰"),
    ("radio", "📻"),
    ("rage", "😡"),
    ("rainbow", "🌈"),
    ("raised_hand", "✋"),
    ("raised_hands", "🙌"),
    ("ramen", "🍜"),
    ("recycle", "♻️"),
    ("red_circle", "🔴"),
    ("registered", "®️"),
    ("relaxed", "☺️"),
    ("relieved", "😌"),
    ("repeat", "🔁"),
    ("rewind", "⏪"),
    ("ribbon", "🎀"),
    ("rice", "🍚"),
    ("ring", "💍"),
    ("robot", "🤖"),
    ("rocket", "🚀"),
    ("rofl", "🤣"),
    ("roll_eyes", "🙄"),
    ("rose", "🌹"),
    ("rotating_light", "🚨"),
    ("round_pushpin", "📍"),
    ("runner", "🏃"),
    ("santa", "🎅"),
    ("satellite", "📡"),
    ("satisfied", "😆"),
    ("scissors", "✂️"),
    ("scream", "😱"),
    ("scroll", "📜"),
    ("seat", "💺"),
    ("second_place_medal", "🥈"),
    ("see_no_evil", "🙈"),
    ("seedling", "🌱"),
    ("shield", "🛡️"),
    ("ship", "🚢"),
    ("shirt", "👕"),
    ("shrug", "🤷"),
    ("signal_strength", "📶"),
    ("skull", "💀"),
    ("sleeping", "😴"),
    ("sleepy", "😪"),
    ("slightly_frowning_face", "🙁"),
    ("slightly_smiling_face", "🙂"),
    ("small_blue_diamond", "🔹"),
    ("small_orange_diamond", "🔸"),
    ("small_red_triangle", "🔺"),
    ("small_red_triangle_down", "🔻"),
    ("smile", "😄"),
    ("smiley", "😃"),
    ("smiling_imp", "😈"),
    ("smirk", "😏"),
    ("smoking", "🚬"),
    ("snail", "🐌"),
    ("snake", "🐍"),
    ("snowflake", "❄️"),
    ("snowman", "⛄"),
    ("sob", "😭"),
    ("soccer", "⚽"),
    ("soon", "🔜"),
    ("sos", "🆘"),
    ("sound", "🔉"),
    ("spades", "♠️"),
    ("sparkle", "❇️"),
    ("sparkler", "🎇"),
    ("sparkles", "✨"),
    ("sparkling_heart", "💖"),
    ("speak_no_evil", "🙊"),
    ("speaker", "🔈"),
    ("speech_balloon", "💬"),
    ("star", "⭐"),
    ("star2", "🌟"),
    ("stars", "🌠"),
    ("stop_sign", "🛑"),
    ("stopwatch", "⏱️"),
    ("straight_ruler", "📏"),
    ("strawberry", "🍓"),
    ("stuck_out_tongue", "😛"),
    ("stuck_out_tongue_closed_eyes", "😝"),
    ("stuck_out_tongue_winking_eye", "😜"),
    ("sun_with_face", "🌞"),
    ("sunflower", "🌻"),
    ("sunglasses", "😎"),
    ("sunny", "☀️"),
    ("sunrise", "🌅"),
    ("sushi", "🍣"),
    ("sweat", "😓"),
    ("sweat_drops", "💦"),
    ("sweat_smile", "😅"),
    ("syringe", "💉"),
    ("tada", "🎉"),
    ("tangerine", "🍊"),
    ("tea", "🍵"),
    ("telephone", "☎️"),
    ("telescope", "🔭"),
    ("tennis", "🎾"),
    ("tent", "⛺"),
    ("thinking", "🤔"),
    ("third_place_medal", "🥉"),
    ("thought_balloon", "💭"),
    ("thumbsdown", "👎"),
    ("thumbsup", "👍"),
    ("ticket", "🎫"),
    ("tiger", "🐯"),
    ("timer_clock", "⏲️"),
    ("tired_face", "😫"),
    ("tm", "™️"),
    ("tomato", "🍅"),
    ("tongue", "👅"),
    ("toolbox", "🧰"),
    ("top", "🔝"),
    ("tophat", "🎩"),
    ("traffic_light", "🚥"),
    ("train", "🚋"),
    ("triangular_flag_on_post", "🚩"),
    ("triangular_ruler", "📐"),
    ("trident", "🔱"),
    ("triumph", "😤"),
    ("trophy", "🏆"),
    ("tropical_drink", "🍹"),
    ("truck", "🚚"),
    ("tulip", "🌷"),
    ("turtle", "🐢"),
    ("tv", "📺"),
    ("twisted_rightwards_arrows", "🔀"),
    ("two_hearts", "💕"),
    ("umbrella", "☔"),
    ("unamused", "😒"),
    ("underage", "🔞"),
    ("unicorn", "🦄"),
    ("unlock", "🔓"),
    ("up", "🆙"),
    ("upside_down_face", "🙃"),
    ("v", "✌️"),
    ("vhs", "📼"),
    ("video_camera", "📹"),
    ("video_game", "🎮"),
    ("violin", "🎻"),
    ("volcano", "🌋"),
    ("warning", "⚠️"),
    ("watch", "⌚"),
    ("watermelon", "🍉"),
    ("wave", "👋"),
    ("wavy_dash", "〰️"),
    ("weary", "😩"),
    ("whale", "🐳"),
    ("wheelchair", "♿"),
    ("white_check_mark", "✅"),
    ("white_circle", "⚪"),
    ("white_small_square", "▫️"),
    ("wink", "😉"),
    ("wolf", "🐺"),
    ("world_map", "🗺️"),
    ("worried", "😟"),
    ("wrench", "🔧"),
    ("writing_hand", "✍️"),
    ("x", "❌"),
    ("yellow_circle", "🟡"),
    ("yellow_heart", "💛"),
    ("yen", "💴"),
    ("yum", "😋"),
    ("zap", "⚡"),
    ("zipper_mouth_face", "🤐"),
    ("zzz", "💤"),
];

/// 按 GitHub/Typora 短码名称查找对应 Unicode Emoji（ASCII 大小写不敏感）。
pub fn lookup_emoji_shortcode(code: &str) -> Option<&'static str> {
    if code.is_empty() || code.len() > 40 {
        return None;
    }
    if code.bytes().all(|b| !b.is_ascii_uppercase()) {
        EMOJI_SHORTCODES
            .binary_search_by_key(&code, |&(k, _)| k)
            .ok()
            .map(|idx| EMOJI_SHORTCODES[idx].1)
    } else {
        let lower = code.to_ascii_lowercase();
        EMOJI_SHORTCODES
            .binary_search_by_key(&lower.as_str(), |&(k, _)| k)
            .ok()
            .map(|idx| EMOJI_SHORTCODES[idx].1)
    }
}

/// 扫描文本中的 `:shortcode:` 并将命中的短码展开为对应 Unicode Emoji（不跨空白、跳过 URL/双冒号/反引号代码）。
pub fn expand_emoji_shortcodes_in_text(text: &str) -> Cow<'_, str> {
    if !text.as_bytes().contains(&b':') {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut out: Option<String> = None;
    let mut last_flushed = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let ticks = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let start = i + ticks;
            if let Some(rel) = find_closing_backticks(&text[start..], ticks) {
                i = start + rel + ticks;
                continue;
            }
            i += ticks;
            continue;
        }
        if bytes[i] == b':'
            && let Some((close_idx, emoji)) = match_emoji_shortcode_at(text, i)
        {
            let buf = out.get_or_insert_with(|| String::with_capacity(text.len()));
            buf.push_str(&text[last_flushed..i]);
            buf.push_str(emoji);
            i = close_idx + 1;
            last_flushed = i;
            continue;
        }
        i += 1;
    }

    match out {
        Some(mut buf) => {
            buf.push_str(&text[last_flushed..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(text),
    }
}

/// 从 `start`（指向开头的 `':'`）扫描单个 `:shortcode:` 语法本身（不检查外部紧邻冒号链）。
fn scan_emoji_token_at(text: &str, start: usize) -> Option<(usize, &'static str)> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b':') {
        return None;
    }
    let max_end = (start + 42).min(bytes.len());
    let mut j = start + 1;
    while j < max_end {
        let b = bytes[j];
        if b == b':' {
            if j == start + 1 {
                return None;
            }
            let code = &text[start + 1..j];
            return lookup_emoji_shortcode(code).map(|e| (j, e));
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+')) {
            return None;
        }
        j += 1;
    }
    None
}

/// 判断 `end_pos` 之前是否紧邻一段合法的连续 `:emoji:` 链（如 `:smile::rocket:`），
/// 用于把连续短码与 `std::x::y` / `crate::link::open` 等双冒号路径严格区分开。
fn preceded_by_valid_emoji_chain(text: &str, mut end_pos: usize) -> bool {
    let bytes = text.as_bytes();
    let mut steps = 0usize;
    while end_pos >= 3 && bytes[end_pos - 1] == b':' && steps < 32 {
        steps += 1;
        let close = end_pos - 1;
        let min_open = close.saturating_sub(41);
        let mut open = None;
        let mut k = close;
        while k > min_open {
            k -= 1;
            let b = bytes[k];
            if b == b':' {
                if k + 1 < close {
                    open = Some(k);
                }
                break;
            }
            if !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+')) {
                break;
            }
        }
        let Some(open_idx) = open else {
            return false;
        };
        if lookup_emoji_shortcode(&text[open_idx + 1..close]).is_none() {
            return false;
        }
        if open_idx == 0 {
            return true;
        }
        let before = bytes[open_idx - 1];
        if before.is_ascii_alphanumeric() {
            return false;
        }
        if before != b':' {
            return true;
        }
        end_pos = open_idx;
    }
    false
}

/// 判断 `start` 起是否紧跟一段合法的连续 `:emoji:` 链（且链尾不紧贴字母数字或悬空双冒号）。
fn followed_by_valid_emoji_chain(text: &str, mut start: usize) -> bool {
    let bytes = text.as_bytes();
    let mut steps = 0usize;
    while steps < 32 {
        steps += 1;
        let Some((close, _)) = scan_emoji_token_at(text, start) else {
            return false;
        };
        let Some(&next) = bytes.get(close + 1) else {
            return true;
        };
        if next.is_ascii_alphanumeric() {
            return false;
        }
        if next != b':' {
            return true;
        }
        start = close + 1;
    }
    false
}

/// 从 `start`（指向开头的 `':'`）尝试匹配 `:shortcode:`，成功返回 `(闭合冒号字节偏移, Unicode Emoji)`。
pub fn match_emoji_shortcode_at(text: &str, start: usize) -> Option<(usize, &'static str)> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b':') {
        return None;
    }
    // 排除紧跟在字母数字后的冒号（如 `http:`、`12:30`）与 `::` 路径分隔符（如 `std::x::y`），
    // 同时允许真正连续拼写的短码（如 `好评:smile::rocket:赞`）。
    if start > 0 {
        let prev = bytes[start - 1];
        if prev.is_ascii_alphanumeric() {
            return None;
        }
        if prev == b':' && !preceded_by_valid_emoji_chain(text, start) {
            return None;
        }
    }
    let (close, emoji) = scan_emoji_token_at(text, start)?;
    if let Some(&next) = bytes.get(close + 1) {
        if next.is_ascii_alphanumeric() {
            return None;
        }
        if next == b':' && !followed_by_valid_emoji_chain(text, close + 1) {
            return None;
        }
    }
    Some((close, emoji))
}

fn find_closing_backticks(text: &str, count: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if run == count {
                return Some(i);
            }
            i += run;
            continue;
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcode_table_is_strictly_sorted_and_unique() {
        for pair in EMOJI_SHORTCODES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "EMOJI_SHORTCODES 未严格递增或存在重复: {:?} vs {:?}",
                pair[0].0,
                pair[1].0
            );
            assert!(
                !pair[0].1.is_empty(),
                "短码 {:?} 映射的 Emoji 为空",
                pair[0].0
            );
        }
    }

    #[test]
    fn lookup_and_expand_common_shortcodes() {
        assert_eq!(lookup_emoji_shortcode("rocket"), Some("🚀"));
        assert_eq!(lookup_emoji_shortcode("ROCKET"), Some("🚀"));
        assert_eq!(lookup_emoji_shortcode("white_check_mark"), Some("✅"));
        assert_eq!(lookup_emoji_shortcode("+1"), Some("👍"));
        assert_eq!(lookup_emoji_shortcode("nonexistent_code"), None);

        assert_eq!(
            expand_emoji_shortcodes_in_text("发布 :rocket: 成功 :white_check_mark:"),
            "发布 🚀 成功 ✅"
        );
        // 连续短码与紧贴中文均应正常工作
        assert_eq!(
            expand_emoji_shortcodes_in_text("好评:smile::rocket:赞"),
            "好评😄🚀赞"
        );
        // URL、时间、Rust 路径与行内代码不应误替换
        assert_eq!(
            expand_emoji_shortcodes_in_text("http://example.com 12:30:00 std::vec `:rocket:`"),
            "http://example.com 12:30:00 std::vec `:rocket:`"
        );
    }
}
