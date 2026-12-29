//! Artwork, own copies and host browsing: what a caller may send and read,
//! and that no link planted below a folder the program owns is followed.

mod game_support;

#[path = "game_files/art.rs"]
mod art;
#[path = "game_files/browse.rs"]
mod browse;
#[path = "game_files/fix.rs"]
mod fix;
#[path = "game_files/oracle_browse.rs"]
mod oracle_browse;
#[path = "game_files/oracle_own.rs"]
mod oracle_own;
#[path = "game_files/own.rs"]
mod own;
#[path = "game_files/own_fail.rs"]
mod own_fail;
#[path = "game_files/own_places.rs"]
mod own_places;
#[path = "game_files/own_start.rs"]
mod own_start;
#[path = "game_files/own_walk.rs"]
mod own_walk;
