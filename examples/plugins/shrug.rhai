// @name Shrug
// @author rustcord
// @version 1.0
// @description Type /shrug at the start of a message to add ¯\_(ツ)_/¯, or /upper to SHOUT it.

fn on_send(text, place) {
    if text.starts_with("/shrug") {
        let rest = text.sub_string(6);
        rest.trim();
        if rest == "" {
            return "¯\\_(ツ)_/¯";
        }
        return rest + " ¯\\_(ツ)_/¯";
    }
    if text.starts_with("/upper ") {
        let rest = text.sub_string(7);
        return rest.to_upper();
    }
    // Returning nothing leaves the message as it was written.
}
