// @name Keyword alert
// @author rustcord
// @version 1.0
// @description Shows a notice when a message contains one of your keywords, and counts them.

// The words to watch for, in lower case.
const WORDS = ["rustcord", "release"];

fn on_message(message) {
    if message.own {
        return;
    }
    let text = message.content.to_lower();
    for word in global::WORDS {
        if text.contains(word) {
            let seen = get("seen");
            if seen == () {
                seen = 0;
            }
            seen += 1;
            set("seen", seen);
            notice(`${message.author} mentioned "${word}" (${seen} so far)`);
            return;
        }
    }
}
