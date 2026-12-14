use discord_rich_presence::{
    DiscordIpc, DiscordIpcClient,
    activity::{Activity, Timestamps},
};
use std::{sync::mpsc, thread, time::Duration};

fn valid_id(id: &str) -> bool {
    id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok_and(|n| n > 0)
}

pub fn application_id() -> Option<String> {
    std::env::var("VODKA_DISCORD_APP_ID")
        .ok()
        .or_else(|| option_env!("VODKA_DISCORD_APP_ID").map(String::from))
        .filter(|id| valid_id(id))
}

pub fn start(started: u64) -> Option<mpsc::Sender<()>> {
    let id = application_id()?;
    let (stop, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("discord-presence".into())
        .spawn(move || {
            let mut connection: Option<DiscordIpcClient> = None;
            let activity = Activity::new()
                .details("Grand Theft Auto VI")
                .timestamps(Timestamps::new().start(started as i64));
            loop {
                if connection.is_none() {
                    let mut client = DiscordIpcClient::new(&id);
                    if client.connect().is_ok() {
                        connection = Some(client);
                    }
                }
                if receiver.try_recv() != Err(mpsc::TryRecvError::Empty) {
                    break;
                }
                if let Some(client) = connection.as_mut() {
                    if client.set_activity(activity.clone()).is_err() {
                        connection = None;
                    }
                }
                if receiver.recv_timeout(Duration::from_secs(30))
                    != Err(mpsc::RecvTimeoutError::Timeout)
                {
                    if let Some(mut client) = connection {
                        let _ = client.clear_activity();
                        let _ = client.close();
                    }
                    break;
                }
            }
        })
        .ok()?;
    Some(stop)
}

#[cfg(test)]
mod tests {
    #[test]
    fn application_ids_are_positive_decimal_snowflakes() {
        assert!(super::valid_id("123456789012345678"));
        for id in ["", "0", "+42", "invalid", "18446744073709551616"] {
            assert!(!super::valid_id(id));
        }
    }
}
