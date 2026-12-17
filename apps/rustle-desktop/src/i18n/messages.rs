use super::{Language, Locale};
use std::fmt::Display;

macro_rules! messages {
    ($($name:ident($($arg:ident),+) => $en:literal, $zh:literal;)*) => {
        impl Locale {
            $(pub fn $name(self, $($arg: impl Display),+) -> String {
                match self.language {
                    Language::English => format!($en, $($arg),+),
                    Language::Chinese => format!($zh, $($arg),+),
                }
            })*
        }
    };
}

messages! {
    no_results(keyword) => "No results for “{}”", "未找到 \"{}\" 的相关结果";
    episodes(count) => "Episodes: {}", "{} 期节目";
    delete_playlist(name) => "Delete “{}”? This cannot be undone.", "确定要删除歌单「{}」吗？此操作无法撤销。";
    hours_minutes(hours, minutes) => "About {} h {} min", "约 {} 小时 {} 分钟";
    minutes(count) => "{} min", "{} 分钟";
    months_ago(count) => "{} mo ago", "{}个月前";
    days_ago(count) => "{} d ago", "{}天前";
    hours_ago(count) => "{} h ago", "{}小时前";
    minutes_ago(count) => "{} min ago", "{}分钟前";
    queue_skipped(count,skipped) => "Queued: {} · Already queued or downloaded: {}", "已加入队列：{} 首 · 已在队列中或已下载：{} 首";
    queued_downloads(count) => "Tracks added to the download queue: {}", "已添加 {} 首到下载队列";
    download_added(artist, title) => "Queued for download: {} – {}", "已加入下载: {} - {}";
    skipped_files(count) => "Unreadable files skipped: {}", "已跳过 {} 个无法打开的文件";
    import_playlist_failed(reason) => "Could not create the import playlist: {}", "创建导入歌单失败：{}";
    library_failed(reason) => "Could not create the local library: {}", "创建本地媒体库失败：{}";
    watch_error(reason) => "Library watcher error: {}", "本地媒体库监听出错：{}";
    processing(file) => "Processing {}", "正在处理 {}";
    skipped(file, reason) => "Skipped {}: {}", "跳过 {}：{}";
    import_failed(reason) => "Import failed: {}", "导入失败：{}";
    imported(count) => "Import complete. Songs imported: {}", "导入完成！成功导入 {} 首歌曲";
    import_skips(imported, skipped) => "Import complete: {} imported, {} skipped", "导入完成：{} 首成功，{} 个跳过";
    import_errors(imported, skipped, errors) => "Import complete: {} imported, {} skipped, {} failed", "导入完成：{} 首成功，{} 个跳过，{} 个错误";
    invalid_link(reason) => "Invalid link: {}", "无效链接: {}";
    cannot_play(reason) => "Cannot play: {}", "无法播放：{}";
    cannot_load(reason) => "Cannot load song: {}", "无法加载歌曲：{}";
    loading_episodes(count) => "Episodes loaded: {}. Loading more…", "已加载 {} 期，正在加载…";
    episodes_failed(reason) => "Could not load episodes: {}. Loaded episodes are still available. Try again later.", "节目加载失败：{}。已加载内容保留，请稍后重试";
    buffering(percent) => "Buffering ({}%). Wait before seeking.", "正在缓冲中 ({}%)，请稍候再拖动进度";
    playback_stopped(count) => "Playback stopped after {} consecutive failures.", "连续 {} 首歌曲播放失败，已停止播放";
    login_failed(reason) => "Sign-in failed: {}", "登录失败: {}";
    artist_stats(tracks, albums) => "Top songs: {} · Albums: {}", "{} 首热门单曲 · {} 张专辑";
    album_count(count) => "Albums: {}", "{} 张专辑";
    cloud_user(nickname) => "NetEase Cloud Music user: {}", "网易云用户 {}";
    social_stats(following, followers) => "Following: {} · Followers: {}", "关注 {} · 粉丝 {}";
    liked_music(nickname) => "{}’s liked songs", "{} 喜欢的音乐";
    search_error(reason) => "Search failed: {}", "搜索失败: {}";
    page_range(last_page) => "Enter a page number between 1 and {}.", "请输入 1–{} 之间的页码";
    delete_failed(reason) => "Could not delete: {}", "删除失败: {}";
    metadata_error(reason) => "Could not read metadata: {}", "读取元数据失败：{}";
    database_error(reason) => "Could not write to database: {}", "写入数据库失败：{}";
}

impl Locale {
    pub fn social_count(self, value: u64) -> String {
        match self.language {
            Language::Chinese if value >= 10_000 => format!("{:.1}万", value as f64 / 10_000.0),
            _ => value.to_string(),
        }
    }

    pub fn song_count(self, count: usize) -> String {
        match (self.language, count) {
            (Language::English, 1) => "1 song".into(),
            (Language::English, _) => format!("{count} songs"),
            (Language::Chinese, _) => format!("{count} 首歌曲"),
        }
    }

    pub fn queue_count(self, count: usize) -> String {
        match self.language {
            Language::English => self.song_count(count),
            Language::Chinese => format!("{count} 首"),
        }
    }

    pub fn likes(self, count: &str) -> String {
        match (self.language, count) {
            (Language::English, "1") => "1 like".into(),
            (Language::English, _) => format!("{count} likes"),
            (Language::Chinese, _) => format!("{count} 次点赞"),
        }
    }

    pub fn download_confirm(self, name: &str, count: usize) -> String {
        match self.language {
            Language::English => format!("Download {} from “{name}”?", self.song_count(count)),
            Language::Chinese => format!("确定要下载歌单「{name}」中的 {count} 首歌曲吗？"),
        }
    }
}
