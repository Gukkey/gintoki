#[derive(Debug, Clone)]
pub struct GameContext {
    pub discord_id: String,
    pub name: String,
    pub steam_ids: Vec<String>,
    pub refract_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TargetGameId(pub String);

#[derive(Debug, Clone)]
pub struct PlayState {
    pub playtime_minutes: u32,
    pub platform_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum LibraryLookup {
    NotInLibrary,
    InLibrary(Option<PlayState>),
}

#[async_trait::async_trait]
pub trait SyncTarget: Send + Sync {
    fn name(&self) -> &'static str;
    async fn find_game(&self, ctx: &GameContext) -> anyhow::Result<Option<TargetGameId>>;
    async fn lookup_library(&self, id: &TargetGameId) -> anyhow::Result<LibraryLookup>;
    async fn update_playtime(
        &self,
        id: &TargetGameId,
        total_minutes: u32,
        platform_ids: Option<Vec<String>>,
        first_entry: bool,
    ) -> anyhow::Result<()>;
}

pub mod refract;
pub use refract::RefractTarget;
