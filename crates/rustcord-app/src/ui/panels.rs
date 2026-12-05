//! The right-hand panels (members, pins, search results) and the friends page.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Hsla, MouseButton, SharedString, div, px, rgb,
};
use rustcord_proto::Id;
use rustcord_proto::model::{ChannelKind, Status};
use rustcord_state::MemberRow;

use super::widgets::{
    Handle, act, avatar_with_status, icon, icon_button, menu, placeholder, status_label,
};
use super::{Action, AppView, FriendsTab, MenuItem, SidePanel};
use crate::cdn;
use crate::icons::Icon;
use crate::theme;

/// A person as drawn in the member list and on the friends page.
struct Person {
    id: Id,
    name: String,
    color: Option<Hsla>,
    avatar: Option<String>,
    status: Status,
    activity: Option<String>,
}

enum MemberLine {
    Heading(String),
    Person(Person),
}

impl AppView {
    fn person(&self, guild: Option<Id>, user: Id) -> Option<Person> {
        let store = &self.store;
        let known = store.user(user)?;
        Some(Person {
            id: user,
            name: store
                .display_name(guild, user)
                .unwrap_or(known.display_name())
                .to_owned(),
            color: guild
                .filter(|_| self.settings.role_colors)
                .and_then(|g| store.member_color(g, user))
                .map(|c| rgb(c).into()),
            avatar: cdn::avatar(&self.endpoints.cdn, known, 32),
            status: store.user_status(user),
            activity: store
                .presence(user)
                .and_then(|presence| presence.activities.first())
                .map(|activity| activity.summary())
                .filter(|summary| !summary.is_empty()),
        })
    }

    fn render_person(&mut self, person: Person, ring: gpui_kit::Rgba, handle: &Handle) -> Div {
        let image = person
            .avatar
            .as_deref()
            .and_then(|url| self.image(url, 64, 64));
        let offline = person.status == Status::Offline;
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .when(offline, |row| row.opacity(0.45))
            .child(avatar_with_status(
                image,
                &person.name,
                person.id.0,
                32.0,
                person.status,
                ring,
            ))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(person.color.unwrap_or(theme::text().into()))
                            .child(person.name),
                    )
                    .children(person.activity.map(|activity| {
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(activity)
                    })),
            )
            .on_mouse_down(MouseButton::Left, {
                let handle = handle.clone();
                let user = person.id;
                move |event, window, cx| {
                    let _ = handle.update(cx, |this, cx| {
                        this.last_mouse = event.position;
                        this.run(Action::ShowOverlayProfile(user), window, cx);
                    });
                }
            })
    }

    pub(super) fn render_side_panel(
        &mut self,
        handle: &Handle,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match &self.panel {
            Some(SidePanel::Pins { loading, rows }) => {
                let (loading, rows) = (*loading, rows.clone());
                let mut list = div()
                    .id("pins")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll();
                if rows.is_empty() {
                    list = list.child(placeholder(if loading {
                        "Loading pins…"
                    } else {
                        "This channel has no pinned messages."
                    }));
                }
                for (index, row) in rows.iter().enumerate() {
                    let message = self.render_message(
                        row,
                        ("pin-message", index).into(),
                        false,
                        false,
                        false,
                        handle,
                    );
                    list = list.child(
                        card(("pin", index), message).on_click(act(handle, Action::JumpTo(row.id))),
                    );
                }
                Some(
                    wide_panel("Pinned Messages".into(), handle)
                        .child(list)
                        .into_any_element(),
                )
            }
            Some(SidePanel::Search {
                loading,
                total,
                rows,
            }) => {
                let (loading, total, rows) = (*loading, *total, rows.clone());
                let title: SharedString = if loading {
                    "Searching…".into()
                } else if total == 1 {
                    "1 result".into()
                } else {
                    format!("{total} results").into()
                };
                let mut list = div()
                    .id("search-results")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll();
                if rows.is_empty() && !loading {
                    list = list.child(placeholder("Nothing matched your search."));
                }
                for (index, (channel, row)) in rows.iter().enumerate() {
                    let name = self.store.channel(*channel).and_then(|c| c.name.clone());
                    let message = self.render_message(
                        row,
                        ("hit-message", index).into(),
                        false,
                        false,
                        false,
                        handle,
                    );
                    let hit = div()
                        .flex()
                        .flex_col()
                        .children(name.map(|name| {
                            div()
                                .px_4()
                                .pt_2()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_muted())
                                .child(format!("# {name}"))
                        }))
                        .child(message);
                    list = list.child(card(("hit", index), hit.into_any_element()).on_click(act(
                        handle,
                        Action::JumpToIn {
                            channel: *channel,
                            message: row.id,
                        },
                    )));
                }
                Some(wide_panel(title, handle).child(list).into_any_element())
            }
            None if self.settings.show_member_list => self.render_members(handle),
            None => None,
        }
    }

    fn render_members(&mut self, handle: &Handle) -> Option<AnyElement> {
        let channel = self.store.channel(self.selected_channel?)?;
        let guild = self.selected_guild;
        let mut lines = Vec::new();
        match guild {
            Some(guild_id) => {
                let list = self.store.member_list(guild_id);
                for row in list.map(|list| list.rows.as_slice()).unwrap_or_default() {
                    match row {
                        MemberRow::Group { id, count } => {
                            let name = match id.as_str() {
                                "online" => "Online".to_owned(),
                                "offline" => "Offline".to_owned(),
                                role => role
                                    .parse()
                                    .ok()
                                    .and_then(|role| self.store.role(guild_id, Id(role)))
                                    .map_or_else(|| "Members".to_owned(), |role| role.name.clone()),
                            };
                            lines.push(MemberLine::Heading(format!(
                                "{} — {count}",
                                name.to_uppercase()
                            )));
                        }
                        MemberRow::Member(user) => {
                            if let Some(person) = self.person(guild, *user) {
                                lines.push(MemberLine::Person(person));
                            }
                        }
                    }
                }
            }
            None if channel.kind == ChannelKind::GroupDm => {
                let mut ids: Vec<Id> = channel.recipients.iter().map(|user| user.id).collect();
                ids.extend(self.store.me().map(|me| me.id));
                lines.push(MemberLine::Heading(format!("MEMBERS — {}", ids.len())));
                lines.extend(
                    ids.into_iter()
                        .filter_map(|user| self.person(None, user))
                        .map(MemberLine::Person),
                );
            }
            None => return None,
        }

        let mut list = div()
            .id("members")
            .w(px(theme::SIDE_PANEL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .px_2()
            .pb_2()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .bg(theme::bg_sidebar());
        if lines.is_empty() {
            list = list.child(
                div()
                    .pt_6()
                    .px_2()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child("Loading members…"),
            );
        }
        for line in lines {
            list = list.child(match line {
                MemberLine::Heading(text) => div()
                    .h(px(40.0))
                    .flex_shrink_0()
                    .px_2()
                    .pt_5()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .truncate()
                    .child(text),
                MemberLine::Person(person) => div()
                    .when_some(guild, |row, guild| {
                        let user = person.id;
                        row.on_mouse_down(
                            MouseButton::Right,
                            menu(handle, move |this| this.member_menu(guild, user)),
                        )
                    })
                    .h(px(42.0))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(self.render_person(person, theme::bg_sidebar(), handle)),
            });
        }
        let shown = guild
            .and_then(|guild| self.store.member_list(guild))
            .map_or(0, |list| list.rows.len());
        if self.member_chunks < super::MAX_MEMBER_CHUNKS
            && shown >= (self.member_chunks * super::MEMBER_CHUNK) as usize
        {
            list = list.child(
                div()
                    .id("more-members")
                    .h(px(36.0))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child("Show more members")
                    .on_click(act(handle, Action::MoreMembers)),
            );
        }
        Some(list.into_any_element())
    }

    pub(super) fn render_friends(&mut self, tab: FriendsTab, cx: &mut Context<Self>) -> AnyElement {
        let handle = cx.weak_entity();
        // Relationship kinds: 1 friend, 2 blocked, 3 incoming, 4 outgoing request.
        let mut people: Vec<(u8, Person)> = self
            .store
            .relationships()
            .iter()
            .filter_map(|relation| {
                let mut person = self.person(None, relation.id).or_else(|| {
                    let user = relation.user.as_ref()?;
                    Some(Person {
                        id: user.id,
                        name: user.display_name().to_owned(),
                        color: None,
                        avatar: cdn::avatar(&self.endpoints.cdn, user, 32),
                        status: Status::Offline,
                        activity: None,
                    })
                })?;
                if let Some(nickname) = &relation.nickname {
                    person.name = nickname.clone();
                }
                Some((relation.kind, person))
            })
            .filter(|(kind, person)| match tab {
                FriendsTab::Online => *kind == 1 && person.status != Status::Offline,
                FriendsTab::All => *kind == 1,
                FriendsTab::Pending => matches!(kind, 3 | 4),
                FriendsTab::Blocked => *kind == 2,
            })
            .collect();
        people.sort_by_key(|(_, person)| person.name.to_lowercase());

        let tab_button = |label: &'static str, target: FriendsTab| {
            let selected = tab == target;
            div()
                .id(label)
                .px_2()
                .h(px(28.0))
                .flex()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .when(selected, |tab| {
                    tab.bg(theme::bg_selected())
                        .text_color(theme::text_bright())
                })
                .when(!selected, |tab| {
                    tab.text_color(theme::text_muted())
                        .hover(|style| style.bg(theme::bg_hover()))
                })
                .child(label)
                .on_click(act(&handle, Action::ShowFriends(target)))
        };
        let heading = format!(
            "{} — {}",
            match tab {
                FriendsTab::Online => "ONLINE",
                FriendsTab::All => "ALL FRIENDS",
                FriendsTab::Pending => "PENDING",
                FriendsTab::Blocked => "BLOCKED",
            },
            people.len()
        );

        let mut list = div()
            .id("friends")
            .flex_1()
            .min_h_0()
            .px_6()
            .pb_4()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(
                div()
                    .h(px(44.0))
                    .flex_shrink_0()
                    .pt_5()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(heading),
            );
        if people.is_empty() {
            list = list.child(placeholder(match tab {
                FriendsTab::Online => "No friends are online right now.",
                FriendsTab::All => "You have not added any friends yet.",
                FriendsTab::Pending => "There are no pending friend requests.",
                FriendsTab::Blocked => "You have not blocked anyone.",
            }));
        }
        for (kind, mut person) in people {
            let user = person.id;
            if person.activity.is_none() {
                person.activity = Some(
                    match kind {
                        3 => "Incoming friend request",
                        4 => "Outgoing friend request",
                        2 => "Blocked",
                        _ => status_label(person.status),
                    }
                    .to_owned(),
                );
            }
            let mut row = div()
                .id(("friend", user.0))
                .h(px(60.0))
                .flex_shrink_0()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .border_t_1()
                .border_color(theme::divider())
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(theme::bg_hover()))
                .child(self.render_person(person, theme::bg_chat(), &handle));
            row = match kind {
                1 => row
                    .child(icon_button(
                        "message",
                        Icon::Message,
                        &handle,
                        Action::OpenDm(user),
                    ))
                    .on_mouse_down(
                        MouseButton::Right,
                        menu(&handle, move |_| {
                            vec![
                                MenuItem::new("Message", Action::OpenDm(user)),
                                MenuItem::new(
                                    "Remove friend",
                                    Action::SetFriend {
                                        user,
                                        friend: false,
                                    },
                                )
                                .danger(),
                            ]
                        }),
                    ),
                3 => row
                    .child(icon_button(
                        "accept",
                        Icon::Check,
                        &handle,
                        Action::SetFriend { user, friend: true },
                    ))
                    .child(icon_button(
                        "ignore",
                        Icon::Close,
                        &handle,
                        Action::SetFriend {
                            user,
                            friend: false,
                        },
                    )),
                4 => row.child(icon_button(
                    "cancel",
                    Icon::Close,
                    &handle,
                    Action::SetFriend {
                        user,
                        friend: false,
                    },
                )),
                _ => row,
            };
            list = list.child(row);
        }

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::bg_chat())
            .child(
                div()
                    .h(px(48.0))
                    .flex_shrink_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme::bg_darkest())
                    .child(icon(Icon::Friends, 22.0, theme::text_muted()))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child("Friends"),
                    )
                    .child(div().w(px(1.0)).h(px(24.0)).bg(theme::divider()))
                    .child(tab_button("Online", FriendsTab::Online))
                    .child(tab_button("All", FriendsTab::All))
                    .child(tab_button("Pending", FriendsTab::Pending))
                    .child(tab_button("Blocked", FriendsTab::Blocked)),
            )
            .children(self.notice.clone().map(|notice| {
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(theme::bg_darkest())
                    .bg(theme::danger())
                    .child(notice)
            }))
            .child(list)
            .into_any_element()
    }
}

/// The frame of the pins and search panels.
fn wide_panel(title: SharedString, handle: &Handle) -> Div {
    div()
        .w(px(420.0))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(theme::bg_sidebar())
        .child(
            div()
                .h(px(44.0))
                .flex_shrink_0()
                .px_4()
                .flex()
                .items_center()
                .justify_between()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_bright())
                .child(title)
                .child(icon_button(
                    "close-panel",
                    Icon::Close,
                    handle,
                    Action::ClosePanel,
                )),
        )
}

fn card(id: impl Into<gpui_kit::ElementId>, content: AnyElement) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .pb_2()
        .rounded_md()
        .bg(theme::bg_chat())
        .cursor_pointer()
        .overflow_hidden()
        .child(content)
}
