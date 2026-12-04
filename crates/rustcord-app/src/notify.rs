//! Desktop notifications.

/// Shows a notification without blocking the caller. Failures are ignored:
/// a missing notification service must not disturb the app.
pub fn show(title: String, body: String, sound: bool) {
    std::thread::spawn(move || {
        let mut notification = notify_rust::Notification::new();
        notification.appname("rustcord").summary(&title).body(&body);
        if sound {
            #[cfg(target_os = "macos")]
            notification.sound_name("default");
            #[cfg(all(unix, not(target_os = "macos")))]
            notification.sound_name("message-new-instant");
        }
        let _ = notification.show();
    });
}
