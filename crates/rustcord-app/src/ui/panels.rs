//! The right-hand panels (members, pins, search results) and the friends page.

use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Window, div, px, rgb,
};
use rustcord_proto::Id;
use rustcord_proto::model::{ChannelKind, Status};
use rustcord_state::MemberRow;

use super::widgets::{
    Handle, act, avatar_with_status, icon, icon_button, menu, placeholder, status_label,
};
use super::{Action, AppView, FriendsTab, MenuItem, SidePanel, StorePage};
use crate::cdn;
use crate::i18n::{fill, t};
use crate::icons::Icon;
use crate::theme;

/// A person as drawn in the member list and on the friends page.
#[derive(Clone)]
struct Person {
    id: Id,
    name: String,
    color: Option<Hsla>,
    avatar: Option<String>,
    status: Status,
    activity: Option<String>,
    /// What the user is playing, watching or listening to, if anything.
    doing: Option<String>,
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
                .map(crate::i18n::activity)
                .filter(|summary| !summary.is_empty()),
            doing: store.presence(user).and_then(|presence| {
                presence
                    .activities
                    .iter()
                    .find(|activity| activity.kind != 4)
                    .map(crate::i18n::activity)
            }),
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
                        t("Loading pins…")
                    } else {
                        t("This channel has no pinned messages.")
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
                    wide_panel(t("Pinned Messages").into(), handle)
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
                    t("Searching…").into()
                } else if total == 1 {
                    t("1 result").into()
                } else {
                    fill(t("{total} results"), &[("total", &total)]).into()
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
                    list = list.child(placeholder(t("Nothing matched your search.")));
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

    /// The emblems of a profile in a row, or nothing if it has none.
    pub(super) fn render_badges(
        &mut self,
        profile: &rustcord_proto::rest::Profile,
    ) -> Option<gpui_kit::Div> {
        let cdn_base = self.endpoints.cdn.clone();
        let mut strip = div()
            .h(px(28.0))
            .px_1()
            .flex()
            .items_center()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(theme::divider());
        let mut shown = 0;
        for badge in profile.badges.iter().filter(|badge| !badge.icon.is_empty()) {
            let url = format!("{cdn_base}/badge-icons/{}.png", badge.icon);
            if let Some(image) = self.image(&url, 48, 48) {
                strip = strip.child(super::widgets::picture(Some(image), 20.0, 20.0));
                shown += 1;
            }
        }
        (shown > 0).then_some(strip)
    }

    /// A heading and text of a profile card, such as "About Me".
    pub(super) fn profile_section(title: &'static str, text: impl IntoElement) -> gpui_kit::Div {
        div()
            .pt_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text_bright())
                    .child(t(title)),
            )
            .child(div().text_sm().child(text))
    }

    /// The "Favorite Games" board of a profile: covers, four across.
    fn render_games(&mut self, user: Id) -> Option<gpui_kit::Div> {
        let games = self.profile_games.get(&user).cloned()?;
        if games.is_empty() {
            return None;
        }
        let cdn_base = self.endpoints.cdn.clone();
        let mut grid = div().flex().flex_wrap().gap_2();
        for game in games.iter() {
            let url = game.cover.clone().or_else(|| {
                game.icon.as_ref().map(|hash| {
                    format!(
                        "{cdn_base}/app-icons/{}/{hash}.webp?size=256&keep_aspect_ratio=true",
                        game.id
                    )
                })
            });
            let image = url.and_then(|url| self.image(&url, 132, 176));
            grid = grid.child(match image {
                Some(image) => div()
                    .w(px(60.0))
                    .h(px(80.0))
                    .flex_shrink_0()
                    .rounded_lg()
                    .overflow_hidden()
                    .child(
                        gpui_kit::img(gpui_kit::ImageSource::Render(image))
                            .w(px(60.0))
                            .h(px(80.0))
                            .object_fit(gpui_kit::ObjectFit::Cover),
                    ),
                // No cover yet, or none at all: the name on a tile.
                None => div()
                    .w(px(60.0))
                    .h(px(80.0))
                    .p_1()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .bg(theme::bg_chat())
                    .text_size(px(10.0))
                    .text_color(theme::text_muted())
                    .overflow_hidden()
                    .child(game.name.clone()),
            });
        }
        Some(
            div()
                .mt_3()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(theme::divider())
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::text_bright())
                        .child(t("Favorite Games")),
                )
                .child(grid),
        )
    }

    /// The servers shared with a user, each a row that opens it.
    fn render_mutual_guilds(
        &mut self,
        profile: &rustcord_proto::rest::Profile,
        handle: &Handle,
    ) -> Option<gpui_kit::Div> {
        let cdn_base = self.endpoints.cdn.clone();
        let guilds: Vec<(Id, String, Option<String>)> = profile
            .mutual_guilds
            .iter()
            .filter_map(|id| self.store.guild(*id))
            .map(|guild| {
                let icon = guild
                    .icon
                    .as_deref()
                    .map(|hash| cdn::guild_icon(&cdn_base, guild.id, hash, 32));
                (guild.id, guild.name.clone(), icon)
            })
            .collect();
        if guilds.is_empty() {
            return None;
        }
        let title = fill(t("Mutual Servers — {count}"), &[("count", &guilds.len())]);
        let mut list = div().pt_3().flex().flex_col().child(
            div()
                .pb_1()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::text_bright())
                .child(title),
        );
        for (id, name, icon) in guilds {
            let image = icon.as_deref().and_then(|url| self.image(url, 64, 64));
            let initial: String = name.chars().take(1).collect();
            list = list.child(
                div()
                    .id(("mutual-guild", id.0))
                    .h(px(40.0))
                    .px_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_selected()))
                    .child(match image {
                        Some(image) => super::widgets::picture(Some(image), 32.0, 32.0),
                        None => div()
                            .size(px(32.0))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .bg(theme::bg_chat())
                            .text_sm()
                            .child(initial),
                    })
                    .child(div().truncate().text_sm().child(name))
                    .on_click(act(handle, Action::SelectGuild(Some(id)))),
            );
        }
        Some(list)
    }

    /// The other person of a conversation between two, beside the messages.
    fn render_dm_profile(
        &mut self,
        user: rustcord_proto::model::User,
        handle: &Handle,
    ) -> AnyElement {
        let name = user.display_name().to_owned();
        let status = self.store.user_status(user.id);
        let url = cdn::avatar(&self.endpoints.cdn, &user, 80);
        let image = url.as_deref().and_then(|url| self.image(url, 160, 160));
        let id = user.id;
        let profile = self.profile_of(id);
        let note = self.note_of(id);
        let banner_url = profile
            .as_ref()
            .and_then(|profile| profile.banner.as_deref())
            .map(|hash| cdn::banner(&self.endpoints.cdn, id, hash));
        let banner_image = banner_url.and_then(|url| self.image(&url, 648, 240));
        let banner = match banner_image {
            Some(image) => super::widgets::picture(Some(image), 324.0, 120.0),
            None => div().h(px(120.0)).flex_shrink_0().bg(
                match profile.as_ref().and_then(|profile| profile.accent) {
                    Some(color) => gpui_kit::rgb(color),
                    None => theme::avatar_color(id.0),
                },
            ),
        };
        let badges = profile
            .as_ref()
            .and_then(|profile| self.render_badges(profile));
        let bio = profile
            .as_ref()
            .map(|profile| profile.bio.clone())
            .filter(|bio| !bio.is_empty());
        let mutual = profile
            .as_ref()
            .and_then(|profile| self.render_mutual_guilds(profile, handle));
        let games = self.render_games(id);
        let listening = self.render_listening_card(id);
        div()
            .w(px(340.0))
            .h_full()
            .flex_shrink_0()
            .p_2()
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .overflow_hidden()
                    .bg(theme::bg_sidebar())
                    .child(banner)
                    .child(
                        div()
                            .px_4()
                            .mt(px(-40.0))
                            .child(super::widgets::avatar_with_status(
                                image,
                                &name,
                                id.0,
                                80.0,
                                status,
                                theme::bg_sidebar(),
                            )),
                    )
                    .child(
                        div()
                            .px_4()
                            .pt_3()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::text_bright())
                                    .child(name),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_sm().child(user.username.clone()))
                                    .children(badges),
                            )
                            .children(listening)
                            .children(bio.map(|bio| Self::profile_section("About Me", bio)))
                            .child(Self::profile_section(
                                "Member Since:",
                                super::rows::date_of(id.timestamp_ms()),
                            ))
                            .child(
                                Self::profile_section(
                                    "Note",
                                    div()
                                        .text_color(if note.is_some() {
                                            theme::text()
                                        } else {
                                            theme::text_muted()
                                        })
                                        .child(
                                            note.unwrap_or_else(|| t("Click to add a note").into()),
                                        ),
                                )
                                .id("dm-note")
                                .cursor_pointer()
                                .on_click(act(handle, Action::AskPrompt(super::Prompt::Note(id)))),
                            )
                            .children(games)
                            .children(mutual),
                    )
                    .child(div().flex_1())
                    .child(
                        div().p_3().flex().flex_col().child(
                            super::widgets::button(
                                "dm-full-profile",
                                t("View Full Profile"),
                                theme::bg_button(),
                            )
                            .on_click(act(handle, Action::ShowOverlayProfile(id))),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_members(&mut self, handle: &Handle) -> Option<AnyElement> {
        let channel = self.store.channel(self.selected_channel?)?;
        if channel.kind == ChannelKind::Dm {
            let user = channel.recipients.first()?.clone();
            return Some(self.render_dm_profile(user, handle));
        }
        let guild = self.selected_guild;
        let mut lines = Vec::new();
        match guild {
            Some(guild_id) => {
                let list = self.store.member_list(guild_id);
                for row in list.map(|list| list.rows.as_slice()).unwrap_or_default() {
                    match row {
                        MemberRow::Group { id, count } => {
                            let name = match id.as_str() {
                                "online" => t("Online").to_owned(),
                                "offline" => t("Offline").to_owned(),
                                role => role
                                    .parse()
                                    .ok()
                                    .and_then(|role| self.store.role(guild_id, Id(role)))
                                    .map_or_else(
                                        || t("Members").to_owned(),
                                        |role| role.name.clone(),
                                    ),
                            };
                            lines.push(MemberLine::Heading(format!("{} — {count}", name)));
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
                lines.push(MemberLine::Heading(format!(
                    "{} — {}",
                    t("Members"),
                    ids.len()
                )));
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
            .border_l_1()
            .border_color(theme::divider())
            .bg(theme::bg_sidebar());
        if lines.is_empty() {
            list = list.child(
                div()
                    .pt_6()
                    .px_2()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(t("Loading members…")),
            );
        }
        for line in lines {
            list = list.child(match line {
                MemberLine::Heading(text) => div()
                    .h(px(40.0))
                    .flex_shrink_0()
                    .px_2()
                    .pt_5()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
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
                    .child(t("Show more members"))
                    .on_click(act(handle, Action::MoreMembers)),
            );
        }
        Some(list.into_any_element())
    }

    pub(super) fn render_friends(
        &mut self,
        tab: FriendsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = cx.weak_entity();
        let query = self.friends_search.read(cx).value().trim().to_lowercase();
        // Relationship kinds: 1 friend, 2 blocked, 3 incoming, 4 outgoing request.
        let everyone: Vec<(u8, Person)> = self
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
                        doing: None,
                    })
                })?;
                if let Some(nickname) = &relation.nickname {
                    person.name = nickname.clone();
                }
                Some((relation.kind, person))
            })
            .collect();
        let pending = everyone
            .iter()
            .filter(|(kind, _)| matches!(kind, 3 | 4))
            .count();
        let active: Vec<Person> = everyone
            .iter()
            .filter(|(kind, person)| *kind == 1 && person.doing.is_some())
            .map(|(_, person)| person.clone())
            .collect();
        let mut people: Vec<(u8, Person)> = everyone
            .into_iter()
            .filter(|(kind, person)| match tab {
                FriendsTab::Online => *kind == 1 && person.status != Status::Offline,
                FriendsTab::All => *kind == 1,
                FriendsTab::Pending => matches!(kind, 3 | 4),
                FriendsTab::Blocked => *kind == 2,
                FriendsTab::Add => false,
            })
            .filter(|(_, person)| query.is_empty() || person.name.to_lowercase().contains(&query))
            .collect();
        people.sort_by_key(|(_, person)| person.name.to_lowercase());

        let tab_button = |label: &'static str, target: FriendsTab| {
            let selected = tab == target;
            div()
                .id(label)
                .px_3()
                .h(px(32.0))
                .flex()
                .flex_shrink_0()
                .items_center()
                .rounded_lg()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .when(selected, |tab| {
                    tab.bg(theme::bg_selected())
                        .text_color(theme::text_bright())
                })
                .when(!selected, |tab| {
                    tab.text_color(theme::text_muted())
                        .hover(|style| style.bg(theme::bg_hover()).text_color(theme::text()))
                })
                .child(label)
                .on_click(act(&handle, Action::ShowFriends(target)))
        };
        let adding = tab == FriendsTab::Add;
        let add_button = div()
            .id("add-friend")
            .px_3()
            .h(px(32.0))
            .flex()
            .flex_shrink_0()
            .items_center()
            .rounded_lg()
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .when(adding, |button| {
                button
                    .bg(theme::mention_bg())
                    .text_color(theme::mention_text())
            })
            .when(!adding, |button| {
                button
                    .bg(theme::accent())
                    .text_color(gpui_kit::white())
                    .hover(|style| style.opacity(0.9))
            })
            .child(t("Add Friend"))
            .on_click(act(&handle, Action::ShowFriends(FriendsTab::Add)));

        let header = div()
            .h(px(theme::HEADER_HEIGHT))
            .flex_shrink_0()
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme::divider())
            .child(icon(Icon::FriendsFill, 20.0, theme::text_muted()))
            .child(
                div()
                    .flex_shrink_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_bright())
                    .child(t("Friends")),
            )
            .child(
                div()
                    .mx_2()
                    .size(px(4.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(theme::text_muted())
                    .opacity(0.5),
            )
            .child(tab_button(t("Online"), FriendsTab::Online))
            .child(tab_button(t("All"), FriendsTab::All))
            .when(pending > 0 || tab == FriendsTab::Pending, |row| {
                row.child(tab_button(t("Pending"), FriendsTab::Pending))
            })
            .child(tab_button(t("Blocked"), FriendsTab::Blocked))
            .child(add_button)
            .child(div().flex_1())
            .child(icon_button(
                "new-group",
                Icon::MessagePlus,
                &handle,
                Action::OpenSwitcher,
            ));

        let content = if adding {
            let empty = self.friend_name.read(cx).value().trim().is_empty();
            self.render_add_friend(empty, &handle)
        } else {
            self.render_friend_list(tab, people, !query.is_empty(), &handle)
        };
        // The column of what friends are up to gives way on a narrow window.
        let roomy = f32::from(window.viewport_size().width) >= 1100.0;

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::bg_chat())
            .child(header)
            .children(self.notice.clone().map(|notice| {
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(gpui_kit::white())
                    .bg(theme::danger())
                    .child(notice)
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(content)
                    .when(roomy, |row| {
                        row.child(self.render_active_now(active, &handle))
                    }),
            )
            .into_any_element()
    }

    /// The search box, the count and the rows of one tab of the friends page.
    fn render_friend_list(
        &mut self,
        tab: FriendsTab,
        people: Vec<(u8, Person)>,
        searching: bool,
        handle: &Handle,
    ) -> AnyElement {
        let heading = format!(
            "{} — {}",
            match tab {
                FriendsTab::Online => t("Online"),
                FriendsTab::All => t("All friends"),
                FriendsTab::Pending => t("Pending"),
                FriendsTab::Blocked | FriendsTab::Add => t("Blocked"),
            },
            people.len()
        );
        let mut list = div()
            .id("friends")
            .flex_1()
            .min_h_0()
            .pl_4()
            .pr_2()
            .pb_4()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        if people.is_empty() {
            list = list.child(placeholder(if searching {
                t("Nobody here goes by that name.")
            } else {
                match tab {
                    FriendsTab::Online => t("No friends are online right now."),
                    FriendsTab::All => t("You have not added any friends yet."),
                    FriendsTab::Pending => t("There are no pending friend requests."),
                    FriendsTab::Blocked | FriendsTab::Add => t("You have not blocked anyone."),
                }
            }));
        }
        for (kind, mut person) in people {
            let user = person.id;
            if person.activity.is_none() {
                person.activity = Some(
                    match kind {
                        3 => t("Incoming friend request"),
                        4 => t("Outgoing friend request"),
                        2 => t("Blocked"),
                        _ => status_label(person.status),
                    }
                    .to_owned(),
                );
            }
            let round = |id: &'static str, shape: Icon, action: Action| {
                div()
                    .id(id)
                    .size(px(36.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_selected()))
                    .child(icon(shape, 20.0, theme::text_muted()))
                    .on_click(act(handle, action))
            };
            let friend_menu = move || {
                vec![
                    MenuItem::new(t("Profile"), Action::ShowOverlayProfile(user)),
                    MenuItem::new(t("Message"), Action::OpenDm(user)),
                    MenuItem::new(
                        t("Remove friend"),
                        Action::SetFriend {
                            user,
                            friend: false,
                        },
                    )
                    .danger(),
                ]
            };
            let mut row = div()
                .id(("friend", user.0))
                .h(px(62.0))
                .flex_shrink_0()
                .mx_2()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .border_t_1()
                .border_color(theme::divider())
                .cursor_pointer()
                .hover(|style| {
                    style
                        .bg(theme::bg_hover())
                        .rounded_lg()
                        .border_color(gpui_kit::transparent_black())
                })
                .child(self.render_friend(person, handle));
            row = match kind {
                1 => row
                    .child(round("message", Icon::MessageFill, Action::OpenDm(user)))
                    .child(
                        div()
                            .id("more")
                            .size(px(36.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::bg_selected()))
                            .child(icon(Icon::MoreVertical, 20.0, theme::text_muted()))
                            .on_mouse_down(MouseButton::Left, menu(handle, move |_| friend_menu())),
                    )
                    .on_mouse_down(MouseButton::Right, menu(handle, move |_| friend_menu())),
                3 => row
                    .child(round(
                        "accept",
                        Icon::Check,
                        Action::SetFriend { user, friend: true },
                    ))
                    .child(round(
                        "ignore",
                        Icon::Close,
                        Action::SetFriend {
                            user,
                            friend: false,
                        },
                    )),
                4 => row.child(round(
                    "cancel",
                    Icon::Close,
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
            .child(
                div()
                    .mt_3()
                    .ml_6()
                    .mr_4()
                    .h(px(40.0))
                    .flex_shrink_0()
                    .pl_1()
                    .pr_3()
                    .flex()
                    .items_center()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::divider())
                    .bg(theme::bg_input())
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.friends_search)
                                .appearance(false)
                                .bordered(false)
                                .cleanable(true),
                        ),
                    )
                    .child(icon(Icon::Search, 16.0, theme::text_muted())),
            )
            .child(
                div()
                    .h(px(52.0))
                    .flex_shrink_0()
                    .ml_6()
                    .flex()
                    .items_center()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text())
                    .child(heading),
            )
            .child(list)
            .into_any_element()
    }

    /// One friend in the friends list: bigger type than the member list.
    fn render_friend(&mut self, person: Person, handle: &Handle) -> Div {
        let image = person
            .avatar
            .as_deref()
            .and_then(|url| self.image(url, 64, 64));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap_3()
            .child(avatar_with_status(
                image,
                &person.name,
                person.id.0,
                32.0,
                person.status,
                theme::bg_chat(),
            ))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child(person.name),
                    )
                    .children(person.activity.map(|activity| {
                        div()
                            .truncate()
                            .text_sm()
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
                        this.run(Action::OpenDm(user), window, cx);
                    });
                }
            })
    }

    /// The page that sends a friend request to a username.
    fn render_add_friend(&mut self, empty: bool, handle: &Handle) -> AnyElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .px_6()
            .pt_5()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text_bright())
                    .child(t("Add Friend")),
            )
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(t("You can add friends with their Discord username.")),
            )
            .child(
                div()
                    .mt_2()
                    .h(px(52.0))
                    .flex_shrink_0()
                    .pl_1()
                    .pr_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::divider())
                    .bg(theme::bg_input())
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.friend_name)
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .child(
                        div()
                            .id("send-request")
                            .px_3()
                            .h(px(32.0))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .rounded_lg()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .bg(theme::accent())
                            .text_color(gpui_kit::white())
                            .when(empty, |button| button.opacity(0.5))
                            .when(!empty, |button| {
                                button
                                    .cursor_pointer()
                                    .hover(|style| style.opacity(0.9))
                                    .on_click(act(handle, Action::AddFriend))
                            })
                            .child(t("Send Friend Request")),
                    ),
            )
            .children(self.friend_sent.clone().map(|name| {
                div().text_sm().text_color(theme::online()).child(fill(
                    t("Success! Your friend request to {name} was sent."),
                    &[("name", &name)],
                ))
            }))
            .into_any_element()
    }

    /// Nitro, the shop or the quests: what it is, and a way to the browser.
    pub(super) fn render_store(&mut self, page: StorePage, cx: &mut Context<Self>) -> AnyElement {
        let handle = cx.weak_entity();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::bg_chat())
            .child(
                div()
                    .h(px(theme::HEADER_HEIGHT))
                    .flex_shrink_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme::divider())
                    .child(icon(page.icon(), 20.0, theme::text_muted()))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_bright())
                            .child(page.label()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .px_6()
                    .child(
                        div()
                            .size(px(72.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(theme::bg_tile())
                            .child(icon(page.icon(), 36.0, theme::text_bright())),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::text_bright())
                            .child(page.label()),
                    )
                    .child(div().text_color(theme::text()).child(page.about()))
                    .child(
                        div()
                            .max_w(px(460.0))
                            .text_sm()
                            .text_center()
                            .text_color(theme::text_muted())
                            .child(t(
                                "Discord serves this part only inside its own app, so rustcord \
                                 opens it in your browser. Purchases and rewards belong to the \
                                 account you are signed in to there.",
                            )),
                    )
                    .child(
                        div()
                            .id("open-store")
                            .mt_2()
                            .px_4()
                            .h(px(38.0))
                            .flex()
                            .items_center()
                            .rounded_lg()
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .bg(theme::accent())
                            .text_color(gpui_kit::white())
                            .hover(|style| style.opacity(0.9))
                            .child(t("Open in browser"))
                            .on_click(act(&handle, Action::OpenUrl(page.url().to_owned()))),
                    ),
            )
            .into_any_element()
    }

    /// The right column of the friends page: what friends are up to.
    fn render_active_now(&mut self, active: Vec<Person>, handle: &Handle) -> AnyElement {
        let mut column = div()
            .id("active-now")
            .w(px(theme::ACTIVE_NOW_WIDTH))
            .flex_shrink_0()
            .h_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .border_l_1()
            .border_color(theme::divider())
            .overflow_y_scroll()
            .child(
                div()
                    .pt_1()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text_bright())
                    .child(t("Active Now")),
            );
        if active.is_empty() {
            column = column.child(
                div()
                    .pt_3()
                    .px_2()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child(t("It's quiet for now...")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_center()
                            .text_color(theme::text_muted())
                            .child(t(
                                "When a friend starts an activity, like playing a game or \
                                 hanging out on voice, we'll show it here!",
                            )),
                    ),
            );
        }
        for person in active {
            let user = person.id;
            let image = person
                .avatar
                .as_deref()
                .and_then(|url| self.image(url, 64, 64));
            column = column.child(
                div()
                    .id(("active", user.0))
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::divider())
                    .bg(theme::bg_card())
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(avatar_with_status(
                        image,
                        &person.name,
                        user.0,
                        32.0,
                        person.status,
                        theme::bg_card(),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_bright())
                                    .child(person.name),
                            )
                            .children(person.doing.map(|doing| {
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(theme::text_muted())
                                    .child(doing)
                            })),
                    )
                    .on_click(act(handle, Action::OpenDm(user))),
            );
        }
        column.into_any_element()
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
