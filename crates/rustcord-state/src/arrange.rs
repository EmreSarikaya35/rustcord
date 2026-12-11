//! Moving servers and folders around in the server bar.

use rustcord_proto::Id;
use rustcord_proto::folders::GuildFolder;

/// Where something dragged in the server bar is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// On a server: the dragged one takes its place, inside the folder the
    /// server is in.
    Guild(Id),
    /// On a folder: the dragged one takes the folder's place in the bar.
    Folder(i64),
    /// Below everything.
    End,
}

fn locate(folders: &[GuildFolder], guild: Id) -> Option<(usize, usize)> {
    folders.iter().enumerate().find_map(|(at, folder)| {
        let inside = folder.guild_ids.iter().position(|id| *id == guild)?;
        Some((at, inside))
    })
}

fn folder_at(folders: &[GuildFolder], id: i64) -> Option<usize> {
    folders.iter().position(|folder| folder.id == Some(id))
}

/// Moves a server. Dropped on a place further down it lands after it,
/// otherwise before it, so it always ends up where the other one was. A
/// folder left empty disappears. Returns whether anything moved.
pub fn move_guild(folders: &mut Vec<GuildFolder>, guild: Id, to: Place) -> bool {
    let Some((from, inside)) = locate(folders, guild) else {
        return false;
    };
    let from_folder = folders[from].id;
    // Whether the server comes from further up in the same list.
    let after = match to {
        Place::Guild(other) if other == guild => return false,
        Place::Guild(other) => {
            let Some((at, at_inside)) = locate(folders, other) else {
                return false;
            };
            match folders[at].id {
                Some(_) => at == from && inside < at_inside,
                None => from_folder.is_none() && from < at,
            }
        }
        Place::Folder(id) => {
            let Some(at) = folder_at(folders, id) else {
                return false;
            };
            from_folder.is_none() && from < at
        }
        Place::End => {
            if from_folder.is_none() && from + 1 == folders.len() {
                return false;
            }
            false
        }
    };

    folders[from].guild_ids.remove(inside);
    if folders[from].guild_ids.is_empty() {
        folders.remove(from);
    }

    let step = usize::from(after);
    match to {
        Place::Guild(other) => {
            let Some((at, at_inside)) = locate(folders, other) else {
                return false;
            };
            if folders[at].id.is_some() {
                folders[at].guild_ids.insert(at_inside + step, guild);
            } else {
                folders.insert(at + step, GuildFolder::single(guild));
            }
        }
        Place::Folder(id) => {
            // The folder is gone when the server was the last one in it.
            let at = folder_at(folders, id).map_or(from.min(folders.len()), |at| at + step);
            folders.insert(at, GuildFolder::single(guild));
        }
        Place::End => folders.push(GuildFolder::single(guild)),
    }
    true
}

/// Moves a whole folder within the bar. Dropped on a server inside another
/// folder it takes that folder's place.
pub fn move_folder(folders: &mut Vec<GuildFolder>, folder: i64, to: Place) -> bool {
    let Some(from) = folder_at(folders, folder) else {
        return false;
    };
    let target = match to {
        Place::Guild(other) => locate(folders, other).map(|(at, _)| at),
        Place::Folder(id) => folder_at(folders, id),
        Place::End => Some(folders.len() - 1),
    };
    let Some(target) = target else {
        return false;
    };
    if target == from {
        return false;
    }
    let moved = folders.remove(from);
    // Removing it pulled everything below up by one, which is exactly the
    // "after" of a move downwards.
    folders.insert(target, moved);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> Vec<GuildFolder> {
        vec![
            GuildFolder::single(Id(1)),
            GuildFolder::folder(7, Some("F".into()), None, vec![Id(2), Id(3), Id(4)]),
            GuildFolder::single(Id(5)),
            GuildFolder::single(Id(6)),
        ]
    }

    fn shape(folders: &[GuildFolder]) -> String {
        folders
            .iter()
            .map(|folder| {
                let ids: Vec<String> = folder.guild_ids.iter().map(Id::to_string).collect();
                match folder.id {
                    Some(_) => format!("[{}]", ids.join(" ")),
                    None => ids.join(" "),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_server_takes_the_place_it_is_dropped_on() {
        let mut folders = bar();
        assert!(move_guild(&mut folders, Id(6), Place::Guild(Id(1))));
        assert_eq!(shape(&folders), "6 1 [2 3 4] 5");
        assert!(move_guild(&mut folders, Id(6), Place::Guild(Id(5))));
        assert_eq!(shape(&folders), "1 [2 3 4] 5 6");
        assert!(move_guild(&mut folders, Id(1), Place::Folder(7)));
        assert_eq!(shape(&folders), "[2 3 4] 1 5 6");
        assert!(move_guild(&mut folders, Id(1), Place::End));
        assert_eq!(shape(&folders), "[2 3 4] 5 6 1");
        assert!(!move_guild(&mut folders, Id(1), Place::End));
        assert!(!move_guild(&mut folders, Id(1), Place::Guild(Id(1))));
        assert!(!move_guild(&mut folders, Id(99), Place::End));
    }

    #[test]
    fn servers_move_into_within_and_out_of_folders() {
        let mut folders = bar();
        assert!(move_guild(&mut folders, Id(5), Place::Guild(Id(3))));
        assert_eq!(shape(&folders), "1 [2 5 3 4] 6");
        assert!(move_guild(&mut folders, Id(2), Place::Guild(Id(4))));
        assert_eq!(shape(&folders), "1 [5 3 4 2] 6");
        assert!(move_guild(&mut folders, Id(4), Place::Guild(Id(5))));
        assert_eq!(shape(&folders), "1 [4 5 3 2] 6");
        // Dropped on its own folder, a server leaves it.
        assert!(move_guild(&mut folders, Id(3), Place::Folder(7)));
        assert_eq!(shape(&folders), "1 3 [4 5 2] 6");
        assert!(move_guild(&mut folders, Id(4), Place::Guild(Id(6))));
        assert_eq!(shape(&folders), "1 3 [5 2] 4 6");
        assert_eq!(folders[2].name.as_deref(), Some("F"));
    }

    #[test]
    fn an_emptied_folder_disappears() {
        let mut folders = vec![
            GuildFolder::single(Id(1)),
            GuildFolder::folder(7, None, None, vec![Id(2)]),
            GuildFolder::single(Id(3)),
        ];
        assert!(move_guild(&mut folders, Id(2), Place::Folder(7)));
        assert_eq!(shape(&folders), "1 2 3");
        assert!(folders.iter().all(|folder| folder.id.is_none()));
    }

    #[test]
    fn folders_move_as_a_whole() {
        let mut folders = bar();
        assert!(move_folder(&mut folders, 7, Place::Guild(Id(6))));
        assert_eq!(shape(&folders), "1 5 6 [2 3 4]");
        assert!(move_folder(&mut folders, 7, Place::Guild(Id(1))));
        assert_eq!(shape(&folders), "[2 3 4] 1 5 6");
        assert!(move_folder(&mut folders, 7, Place::End));
        assert_eq!(shape(&folders), "1 5 6 [2 3 4]");
        assert!(!move_folder(&mut folders, 7, Place::End));
        assert!(!move_folder(&mut folders, 7, Place::Guild(Id(3))));
        assert!(!move_folder(&mut folders, 8, Place::End));
    }
}
