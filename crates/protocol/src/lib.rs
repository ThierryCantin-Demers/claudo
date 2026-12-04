//! Versioned message types shared across the backend and every frontend.
//! Frontends render these; they never contain logic. Also the wire format for
//! the WebSocket transport, so everything here is `serde`-serializable.

use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde::{Deserialize, Serialize};

/// Bumped on any breaking change, such as a new `Command` or `ServerEvent` an older build
/// cannot read. The backend sends it first, in `Hello`.
pub const PROTOCOL_VERSION: u32 = 9;

pub type ConversationId = String;
pub type SessionId = String;
pub type CallId = String;

/// Result of checking the local Claude Code CLI on startup.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemStatus {
    pub claude_installed: bool,
    pub claude_version: Option<String>,
    pub auth: AuthStatus,
}

/// Mirror of `claude auth status --json`. The app never stores tokens; this is
/// only a read of the CLI's own reported state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuthStatus {
    pub logged_in: bool,
    pub method: Option<String>,
    pub api_provider: Option<String>,
    pub email: Option<String>,
    pub subscription_type: Option<String>,
}

impl SystemStatus {
    /// The one hard requirement to use the app: CLI present and logged in.
    pub fn ready(&self) -> bool {
        self.claude_installed && self.auth.logged_in
    }
}

/// How much tool autonomy a turn is granted (maps to `--permission-mode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[default]
    Safe,
    AcceptEdits,
    FullAuto,
}

impl Profile {
    pub fn label(self) -> &'static str {
        match self {
            Profile::Safe => "Safe",
            Profile::AcceptEdits => "Accept edits",
            Profile::FullAuto => "Full auto",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Profile::Safe => "Tools that need approval are denied. Read-only tools still work.",
            Profile::AcceptEdits => {
                "File edits are auto-approved. Shell and other tools are still denied."
            }
            Profile::FullAuto => {
                "Every tool is auto-approved. Claude can run anything in the working directory."
            }
        }
    }
}

/// A model family the CLI offers. Its value is an alias, so choosing "Opus 5.5" keeps
/// running the newest Opus once a later version ships.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOption {
    /// The `--model` value, such as `opus`.
    pub value: String,
    /// The version the alias runs today, such as "Opus 5.5".
    pub label: String,
}

/// A slash command the CLI runs when a message starts with it: built in, or one of the
/// user's skills, commands or plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliCommand {
    /// Without its slash, such as `compact`.
    pub name: String,
    pub description: String,
    /// What it takes after its name, such as `<optional custom summarization instructions>`.
    #[serde(default)]
    pub argument_hint: String,
}

/// The conversation was summarized to free up context, by the user or automatically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Compaction {
    pub auto: bool,
    /// Tokens of context before and after.
    pub before: u64,
    pub after: u64,
    /// What the summary that replaced the conversation says.
    #[serde(default)]
    pub summary: String,
}

/// Model used when the user hasn't chosen one. A `--model` value is an alias
/// (`opus`) or a specific version (`claude-sonnet-5-5`); empty means the CLI's own.
pub const DEFAULT_MODEL: &str = "opus";

/// Subscription usage the CLI reports during each turn; account-wide, not per conversation.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Quota {
    pub five_hour: Option<QuotaWindow>,
    pub seven_day: Option<QuotaWindow>,
    /// When the server measured these, in Unix seconds. The CLI answers an ask for usage
    /// from its saved snapshot, up to an hour old when the usage endpoint refuses it; None
    /// from a peer too old to say.
    #[serde(default)]
    pub measured_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct QuotaWindow {
    /// Fraction of the window used, from 0.0 to 1.0.
    pub used: f32,
    /// When the window resets, in Unix seconds.
    pub resets_at: u64,
}

impl Quota {
    /// Each window with its label and its length in seconds.
    pub fn windows(self) -> [(&'static str, Option<QuotaWindow>, u64); 2] {
        [
            ("Session", self.five_hour, 5 * 3600),
            ("Week", self.seven_day, 7 * 86_400),
        ]
    }
}

/// Where a window stands.
#[derive(Debug, PartialEq)]
pub struct Standing {
    pub used: f32,
    /// Until it resets, or None once past it, until a report says it started again.
    pub left: Option<u64>,
    /// How much an even pace would have used by now.
    pub even: Option<f32>,
    /// Until it runs out at the pace so far, when that comes before its reset.
    pub out_in: Option<u64>,
}

/// Which of a window's seconds its allowance is meant for: every one, or only some, such
/// as workdays for someone who rarely works on weekends.
pub trait Calendar {
    /// How many of the seconds from `from` to `to` count.
    fn counted(&self, from: u64, to: u64) -> u64;
    /// When `seconds` more counted seconds will have been allowed after `from`.
    fn after(&self, from: u64, seconds: u64) -> u64;
    /// How many counted seconds from `from` are meant to be spent by `now`: each as it
    /// passes, unless the calendar spends a day's share over part of the day.
    fn allowed(&self, from: u64, now: u64) -> u64 {
        self.counted(from, now)
    }
}

/// Every second counts.
pub struct EveryDay;

impl Calendar for EveryDay {
    fn counted(&self, from: u64, to: u64) -> u64 {
        to.saturating_sub(from)
    }

    fn after(&self, from: u64, seconds: u64) -> u64 {
        from.saturating_add(seconds)
    }
}

impl QuotaWindow {
    pub fn standing(self, length: u64, now: u64) -> Standing {
        self.standing_by(length, now, &EveryDay)
    }

    /// Where it stands when its allowance is meant for the seconds `calendar` counts: the
    /// even pace and the time it runs out in go by those alone.
    pub fn standing_by(self, length: u64, now: u64, calendar: &impl Calendar) -> Standing {
        let Some(left) = self.resets_at.checked_sub(now).filter(|&left| left > 0) else {
            return Standing {
                used: 0.0,
                left: None,
                even: None,
                out_in: None,
            };
        };
        let start = self.resets_at.saturating_sub(length);
        if calendar.counted(start, self.resets_at) == 0 {
            return self.paced(left, length, now, &EveryDay);
        }
        self.paced(left, length, now, calendar)
    }

    fn paced(self, left: u64, length: u64, now: u64, calendar: &impl Calendar) -> Standing {
        let used = self.used.clamp(0.0, 1.0);
        let start = self.resets_at.saturating_sub(length);
        let total = calendar.counted(start, self.resets_at).max(1);
        let allowed = calendar.allowed(start, now).min(total);
        let even = allowed as f32 / total as f32;
        // A turn or two in a window's first minutes says nothing yet of its pace.
        let judged = used >= 0.1 || even >= 0.1;
        // Behind the even pace it lasts the window, though a calendar handing the last
        // day a whole share past the reset could place a run out before it.
        let out_in = (judged && allowed > 0 && used > even && used < 1.0)
            .then(|| {
                let more = ((1.0 - used) / used * allowed as f32) as u64;
                calendar.after(now, more).saturating_sub(now)
            })
            .filter(|&out_in| out_in < left);
        Standing {
            used,
            left: Some(left),
            even: Some(even),
            out_in,
        }
    }
}

/// How long until a reset, to the minute: "45 min", "4 h 35 min", "2 d 13 h".
pub fn span(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

/// Context usage for the last turn of a conversation, reported by the CLI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
    /// Tokens in the last request's context (input + cache read/creation).
    pub used: u64,
    /// The model's context window, if the CLI reported one.
    pub window: Option<u64>,
}

impl ContextUsage {
    pub fn percent(&self) -> Option<f32> {
        match self.window {
            Some(w) if w > 0 => Some((self.used as f32 / w as f32) * 100.0),
            _ => None,
        }
    }
}

/// A file sent with a message: an image, a PDF, or text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    /// Such as `image/png`; `text/plain` for any text.
    pub media_type: String,
    /// The file's bytes in base64, as the API takes them.
    pub data: String,
}

impl Attachment {
    pub fn new(name: String, media_type: &str, bytes: &[u8]) -> Self {
        Self {
            name,
            media_type: media_type.to_string(),
            data: BASE64_STANDARD.encode(bytes),
        }
    }

    /// A file named `name` as it can be sent, or why it cannot be.
    pub fn file(name: String, bytes: &[u8]) -> Result<Self, String> {
        let extension = name
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_ascii_lowercase())
            .unwrap_or_default();
        let media_type = match extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "pdf" => "application/pdf",
            _ if std::str::from_utf8(bytes).is_ok() => "text/plain",
            _ => return Err(format!("{name} is not an image, a PDF or text")),
        };
        Ok(Self::new(name, media_type, bytes))
    }

    pub fn bytes(&self) -> Option<Vec<u8>> {
        BASE64_STANDARD.decode(&self.data).ok()
    }

    pub fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
    }
}

/// When a turn started and ended, in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TurnTime {
    pub started: u64,
    pub ended: u64,
}

/// Thinking / effort level. `Default` leaves the CLI's default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effort {
    #[default]
    Default,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Effort {
    pub fn label(self) -> &'static str {
        match self {
            Effort::Default => "Default thinking",
            Effort::Low => "Low",
            Effort::Medium => "Medium",
            Effort::High => "High",
            Effort::XHigh => "X-High",
            Effort::Max => "Max",
        }
    }

    /// CLI `--effort` value, or `None` to omit the flag.
    pub fn cli(self) -> Option<&'static str> {
        match self {
            Effort::Default => None,
            Effort::Low => Some("low"),
            Effort::Medium => Some("medium"),
            Effort::High => Some("high"),
            Effort::XHigh => Some("xhigh"),
            Effort::Max => Some("max"),
        }
    }

    pub const ALL: [Effort; 6] = [
        Effort::Default,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];
}

/// One rendered element of a conversation. Text and tool calls interleave in the
/// order Claude produces them. Shared by the transcript reader and every frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Item {
    User(String),
    /// The summary of Claude's reasoning before a reply or tool call.
    Thinking(String),
    Assistant(String),
    Tool(ToolCall),
    /// A message another agent sent; it starts a turn like a user's message does.
    Incoming {
        from: String,
        text: String,
    },
    /// What started a turn Claude Code began by itself, such as a background command ending.
    Notice(String),
    Compacted(Compaction),
    /// A file sent with the message before it.
    File(Attachment),
    /// The turn before it ended.
    Ended(TurnTime),
    Review(Review),
}

/// A code review's findings, as `/code-review` reports them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    /// What the reviewer wrote before its findings, as markdown.
    pub preface: String,
    /// Most severe first.
    pub findings: Vec<Finding>,
    /// What it wrote after them, as markdown.
    pub afterword: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// Relative to the repository reviewed.
    pub file: String,
    /// A line or a range of them, such as `480` or `12-20`.
    pub line: Option<String>,
    /// The defect, as markdown.
    pub summary: String,
    /// The inputs or state that make it go wrong, as markdown.
    pub failure_scenario: Option<String>,
    /// The claim alone, in at most 60 characters.
    #[serde(default)]
    pub title: Option<String>,
    /// Such as `correctness`, `reuse` or `test-coverage`.
    #[serde(default)]
    pub category: Option<String>,
    /// The code does the wrong thing, rather than could be simpler or better tested.
    #[serde(default)]
    pub bug: bool,
    /// `Some(false)` when checking it could not confirm it; `None` when it was not checked.
    #[serde(default)]
    pub confirmed: Option<bool>,
    /// What applying it did, such as "fixed" or "skipped".
    #[serde(default)]
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub call_id: CallId,
    pub name: String,
    /// One line naming what the call acts on (a command, a path, a pattern), or empty.
    #[serde(default)]
    pub summary: String,
    /// What the call says it does, when its tool asks for that (Bash does).
    #[serde(default)]
    pub description: String,
    /// The whole shell command, for a tool that runs one.
    #[serde(default)]
    pub command: Option<String>,
    /// The tool's input as pretty-printed JSON.
    pub input: String,
    pub result: Option<String>,
    pub is_error: bool,
    /// Set when the call runs in the background: its result only says it started.
    #[serde(default)]
    pub background: Option<Background>,
    /// The Agent call whose subagent made this one.
    #[serde(default)]
    pub parent: Option<CallId>,
    /// It starts a subagent, whose calls name it as their `parent`.
    #[serde(default)]
    pub agent: bool,
    /// When it started and ended, in Unix milliseconds. A call in the background ends with
    /// its task, not with the result that said it started.
    #[serde(default)]
    pub started: Option<u64>,
    #[serde(default)]
    pub ended: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Background {
    pub status: TaskStatus,
    /// What it printed, once it ended.
    pub output: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskStatus {
    Running,
    Completed,
    Failed,
    Stopped,
    /// No end was recorded: it ended with the process that ran it.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Deny,
    AllowOnce,
    /// Allow, and stop asking about the request's scope in this conversation.
    AllowAlways,
}

/// A conversation's own model, thinking and permissions, copied from `Settings` when it is
/// created, so changing the defaults leaves it as it is. A `None` field follows `Settings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overrides {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub profile: Option<Profile>,
    /// Bill turns to the Console organisation of the key in `$XDG_CONFIG_HOME/claudo/api-key`
    /// rather than to the subscription. Only `SetApiCredits` changes it.
    #[serde(default)]
    pub api_credits: bool,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none() && self.profile.is_none()
    }
}

/// Sidebar entry for one conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationInfo {
    pub id: ConversationId,
    pub title: String,
    pub cwd: String,
    /// Its working directory is a project folder of the user's, not one claudo made.
    #[serde(default)]
    pub attached: bool,
    /// Put away by the user: listed apart, but kept whole.
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub overrides: Overrides,
    /// Context usage from this conversation's most recent turn.
    #[serde(default)]
    pub context: ContextUsage,
}

/// A Claude Code session claudo has no conversation for, such as one Claude Desktop started.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: SessionId,
    pub title: String,
    /// The folder it last ran in, where claudo continues it.
    pub cwd: String,
    /// The app that started it, such as "Claude Desktop".
    pub source: String,
    /// When it was last written, in Unix seconds.
    pub updated: u64,
}

pub type NodeId = String;

/// What the control room draws: an agent, or something an agent started, such as a Codex
/// run or a subagent. Its `parent` is the edge, so the room is a forest, and its `repo` the
/// cluster it sits in. Several collectors may describe one node, each with the fields it
/// knows, so every field but the id may be missing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    #[serde(default)]
    pub parent: Option<NodeId>,
    #[serde(default)]
    pub kind: Option<NodeKind>,
    /// Such as an agent's herdr name or a run's title.
    #[serde(default)]
    pub name: Option<String>,
    /// What it says it is doing, such as its terminal's title.
    #[serde(default)]
    pub doing: Option<String>,
    #[serde(default)]
    pub state: Option<NodeState>,
    /// The repository it works in, as a path on `machine`.
    #[serde(default)]
    pub repo: Option<String>,
    /// The hostname it runs on.
    #[serde(default)]
    pub machine: Option<String>,
    /// What its agent last noted about itself on the board.
    #[serde(default)]
    pub note: Option<Note>,
    /// Tokens in its last request's context, for an agent with a transcript.
    #[serde(default)]
    pub context: Option<u64>,
    /// When the person last wrote to it, in Unix seconds.
    #[serde(default)]
    pub answered: Option<u64>,
    /// Who runs what an agent started, such as a Codex review; an agent's is in its kind.
    #[serde(default)]
    pub provider: Option<Provider>,
    /// The open pull requests it opened.
    #[serde(default)]
    pub prs: Vec<PullRequest>,
    /// A finished review's digest, as markdown.
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub url: String,
    pub number: u64,
    pub title: String,
    /// `owner/name`.
    pub repo: String,
    pub draft: bool,
    /// Its CI on its last commit; None when it has no checks.
    #[serde(default)]
    pub checks: Option<Checks>,
    /// The branch it merges, and the `owner/name` that holds it, which a fork makes another.
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub head_repo: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Checks {
    Passing,
    Failing,
    Running,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// It needs a person: an answer, a decision, a review.
    pub waiting: bool,
    pub text: String,
    /// The pull request it waits on reviewers for.
    #[serde(default)]
    pub pr: Option<String>,
    /// When it was written, in Unix seconds.
    #[serde(default)]
    pub at: Option<u64>,
}

impl Node {
    /// Takes each field `other` knows and this one does not.
    pub fn fill(&mut self, other: Node) {
        self.parent = self.parent.take().or(other.parent);
        self.kind = self.kind.take().or(other.kind);
        self.name = self.name.take().or(other.name);
        self.doing = self.doing.take().or(other.doing);
        self.state = self.state.take().or(other.state);
        self.repo = self.repo.take().or(other.repo);
        self.machine = self.machine.take().or(other.machine);
        self.note = self.note.take().or(other.note);
        self.context = self.context.take().or(other.context);
        self.answered = self.answered.take().or(other.answered);
        self.provider = self.provider.take().or(other.provider);
        if self.prs.is_empty() {
            self.prs = other.prs;
        }
        self.digest = self.digest.take().or(other.digest);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKind {
    Agent(Provider),
    /// Something an agent runs, by its kind: a folder under `agent-runs` (`review`,
    /// `explore`, `task`), or a job on a dibs machine (`dibs`).
    Run(String),
    Subagent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    Claude,
    Codex,
    /// Another agent herdr knows, by its name there.
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeState {
    Idle,
    Working,
    /// Waiting on a person, such as for an approval.
    Blocked,
    Done,
    Failed,
    Unknown,
}

/// Changes to the control room, sent to every client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RoomEvent {
    /// Every node, to a client that just arrived.
    Snapshot(Vec<Node>),
    /// A node appeared or changed, and is sent whole.
    Upserted(Box<Node>),
    Removed(NodeId),
    /// An `Act` on the node failed, to the client that asked alone.
    Failed {
        node: NodeId,
        detail: String,
        /// The `request` of the `Act`.
        #[serde(default)]
        request: u64,
    },
}

/// The model, thinking and permissions new conversations start with. These are concrete
/// values, so the user isn't guessing what "Default" means.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// `--model` value; empty = the CLI's own configured model.
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub effort: Effort,
    #[serde(default)]
    pub profile: Profile,
    /// Every agent is also reachable from the Claude app and claude.ai/code.
    #[serde(default)]
    pub remote_control: bool,
    /// After each turn, Claude guesses what the user would send next.
    #[serde(default = "yes")]
    pub prompt_suggestions: bool,
    /// What claudo does with each agent, and the CLI's own debug log, go to files.
    #[serde(default)]
    pub debug_log: bool,
}

fn yes() -> bool {
    true
}

fn default_model() -> String {
    DEFAULT_MODEL.to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: default_model(),
            effort: Effort::default(),
            profile: Profile::default(),
            remote_control: false,
            prompt_suggestions: true,
            debug_log: false,
        }
    }
}

/// Frontend -> backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Command {
    GetStatus,
    GetSettings,
    /// Answered by `Models` and `Commands`.
    GetCapabilities,
    /// The subscription's usage windows now, answered with `Quota`. Turns report them too.
    GetUsage,
    UpdateSettings {
        settings: Settings,
    },
    ListConversations,
    /// Answered by `History`, which leaves out the start of a long conversation.
    OpenConversation {
        id: ConversationId,
    },
    /// A page of the entries before the first `before` of a conversation, answered by
    /// `Earlier`.
    LoadEarlier {
        id: ConversationId,
        before: usize,
    },
    /// Every field but `api_credits`, which a client that predates it would clear.
    SetOverrides {
        id: ConversationId,
        overrides: Overrides,
    },
    SetApiCredits {
        id: ConversationId,
        on: bool,
    },
    /// Delete a conversation, its scratch folder and its Claude Code transcript, stopping
    /// its agent first.
    Delete {
        id: ConversationId,
    },
    /// Put a conversation away, or bring it back; nothing of it is deleted.
    Archive {
        id: ConversationId,
        archived: bool,
    },
    /// Give a conversation a title of the user's own; its agent takes it as its name.
    Rename {
        id: ConversationId,
        title: String,
    },
    /// `request` is echoed in the `Created` that answers it, so the client knows where it goes.
    NewScratch {
        request: u64,
    },
    NewAttached {
        path: String,
        request: u64,
    },
    /// Move a conversation that has not started into a project folder, or with `None` back
    /// into a scratch one. Once it has, its session belongs to the folder it started in.
    SetFolder {
        id: ConversationId,
        path: Option<String>,
    },
    /// Answered by `Folders`.
    ListFolders,
    /// Answered by `Sessions`.
    ListSessions,
    /// Continue a session from `Sessions` as a conversation, answered by `Created`. Its first
    /// turn forks the session, so the app that started it keeps it as it was.
    Import {
        session_id: SessionId,
        request: u64,
    },
    SendMessage {
        conversation_id: ConversationId,
        text: String,
        profile: Profile,
        /// `--model` value; empty means use the CLI's configured model.
        model: String,
        effort: Effort,
        #[serde(default)]
        attachments: Vec<Attachment>,
    },
    /// Stop the conversation's running turn. It still ends with `Completed`.
    Stop {
        conversation_id: ConversationId,
    },
    /// Answer an `ApprovalRequested`.
    AnswerApproval {
        conversation_id: ConversationId,
        request_id: String,
        decision: Decision,
    },
    /// Stop the agent a `Waiting` named, and whatever it started.
    StopStray {
        conversation_id: ConversationId,
    },
    /// The conversations on screen, the only ones whose turns end with a `Suggested`.
    OnScreen {
        conversation_ids: Vec<ConversationId>,
    },
    /// Replace the running app with the binary now installed where it was started from,
    /// handing it every agent as it is. Answered only by an `Error` if that fails.
    Restart,
    /// Act on a node of the control room, such as an agent. Answered only by a
    /// `RoomEvent::Failed` if that fails.
    Act {
        node: NodeId,
        action: Action,
        /// Given back in its `Failed`, for one who relays several clients' actions.
        #[serde(default)]
        request: u64,
    },
    /// Run a dibs call dibstop offers, made again here from its name, never from a command
    /// line the client sends. Answered by `DibsAnswer`.
    Dibs {
        machine: String,
        call: dibstop_view::action::Call,
        /// The label of the job it is about, for its title.
        label: String,
    },
    /// How the daemon watches the dibs machines, for every page.
    DibsWatch(DibsWatch),
}

/// The seconds a page may choose between looks at the dibs machines. Each look reaches every
/// machine over ssh; dibstop looks every 10 seconds by default.
pub const DIBS_POLL: std::ops::RangeInclusive<u64> = 2..=120;

/// How the daemon watches the dibs machines, the same for every page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DibsWatch {
    /// Seconds between looks, within `DIBS_POLL`.
    pub poll: u64,
    /// The machines whose CPU, memory and cards are not read; every other one's are.
    #[serde(default)]
    pub no_metrics: Vec<String>,
}

impl Default for DibsWatch {
    fn default() -> Self {
        Self {
            poll: 10,
            no_metrics: Vec::new(),
        }
    }
}

/// A message the person sends agents often, offered as a button beside the box that writes
/// to one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickPrompt {
    pub label: String,
    pub text: String,
}

/// A benchmark a team records, with its latest measurements.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Benchmark {
    pub slug: String,
    pub title: String,
    pub description: String,
    /// What its values are measured along, such as users, when they are.
    pub axis: Option<String>,
    pub quantities: Vec<Quantity>,
    /// Newest first.
    pub measurements: Vec<Measurement>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quantity {
    pub name: String,
    pub unit: String,
    pub higher_is_better: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    /// RFC 3339, in UTC.
    pub at: String,
    pub machine: Option<String>,
    /// One arm, or one per side of a comparison measured together.
    pub arms: Vec<Arm>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Arm {
    pub name: String,
    /// Each repository's commit, as `owner/repo`.
    pub revisions: Vec<(String, String)>,
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Value {
    pub quantity: String,
    /// Where along the benchmark's axis.
    pub point: Option<f64>,
    pub value: f64,
}

/// A dibs machine as the daemon last heard of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DibsMachine {
    pub name: String,
    pub status: Option<dibstop_view::dibs_format::status::Status>,
    /// What it said that was not a status, such as why it could not be reached.
    pub trouble: Option<String>,
    /// It answered with a status this build cannot read, so it is up.
    #[serde(default)]
    pub unreadable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Action {
    /// Bring its terminal forward.
    Focus,
    /// Send it a message, as if typed in its terminal.
    Prompt(String),
}

/// Backend -> frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerEvent {
    /// The first event on a connection to another process, such as the daemon or claudo
    /// on another computer: the backend's `PROTOCOL_VERSION`. Another number means it
    /// runs another build, whose messages this one may not read.
    Hello {
        version: u32,
    },
    /// Every dibs machine, each time a look at them says something new.
    Dibs(Vec<DibsMachine>),
    /// How the daemon watches the dibs machines.
    DibsWatch(DibsWatch),
    /// The team's benchmarks, each time a look at them says something new.
    Benchmarks(Vec<Benchmark>),
    /// The messages the person sends agents often, each time they change.
    QuickPrompts(Vec<QuickPrompt>),
    /// Every open pull request the person authored, each time GitHub says something new.
    PullRequests(Vec<PullRequest>),
    /// This page is for looking only, as a team daemon serves it: it shows the machines and
    /// sends nothing.
    LookOnly,
    /// What a `Dibs` call printed, to the client that asked.
    DibsAnswer {
        title: String,
        body: String,
    },
    Status(SystemStatus),
    Settings(Settings),
    Models(Vec<ModelOption>),
    Commands(Vec<CliCommand>),
    /// Full conversation list.
    Conversations {
        list: Vec<ConversationInfo>,
    },
    /// Answers `NewScratch`, `NewAttached` or `Import`, after the list that includes it.
    Created {
        conversation_id: ConversationId,
        request: u64,
        /// It continues a session that has history: open it like a listed conversation, not
        /// as a new chat.
        #[serde(default)]
        imported: bool,
    },
    /// Answers `ListSessions`, newest first.
    Sessions {
        list: Vec<SessionInfo>,
    },
    /// Answers `ListFolders`: project folders claudo or Claude Code ran in, newest first.
    Folders {
        list: Vec<String>,
    },
    /// Reconstructed history for a conversation the client opened.
    History {
        conversation_id: ConversationId,
        items: Vec<Item>,
        /// How many entries come before these: a long conversation sends its last ones, and
        /// `LoadEarlier` the rest.
        #[serde(default)]
        earlier: usize,
    },
    /// Entries that come before the ones sent so far, and how many still come before them.
    Earlier {
        conversation_id: ConversationId,
        items: Vec<Item>,
        earlier: usize,
    },
    Started {
        conversation_id: ConversationId,
        session_id: SessionId,
    },
    /// The oldest message the client sent that was still waiting reached Claude: it started
    /// a turn, or joined the running one at its next step.
    Delivered {
        conversation_id: ConversationId,
    },
    /// The user's own message, typed elsewhere such as the Claude app through Remote
    /// Control, started a turn the client did not send, or joined the running one.
    Typed {
        conversation_id: ConversationId,
        text: String,
    },
    /// Another agent's message started a turn the client did not send.
    Incoming {
        conversation_id: ConversationId,
        from: String,
        text: String,
    },
    Delta {
        conversation_id: ConversationId,
        text: String,
    },
    ThinkingDelta {
        conversation_id: ConversationId,
        text: String,
    },
    /// A code review's findings, in place of the text or the call that reports them.
    Review {
        conversation_id: ConversationId,
        review: Review,
    },
    ToolStarted {
        conversation_id: ConversationId,
        call: ToolCall,
    },
    ToolResult {
        conversation_id: ConversationId,
        call_id: CallId,
        content: String,
        is_error: bool,
        /// When it arrived, in Unix milliseconds.
        #[serde(default)]
        at: Option<u64>,
    },
    /// Claude wants to make a call that always needs the user's approval, such as
    /// opening an issue or a pull request. The turn waits for `AnswerApproval`.
    ApprovalRequested {
        conversation_id: ConversationId,
        request_id: String,
        call: ToolCall,
        /// What `Decision::AllowAlways` stops asking about, such as `gh issue create`.
        scope: String,
    },
    /// Another frontend answered this approval, so it no longer waits on this one.
    Answered {
        conversation_id: ConversationId,
        request_id: String,
    },
    /// The conversation's agent is a process this app does not run, such as one a killed
    /// claudo left working. Messages to it wait until that process ends, so two agents never
    /// work on one conversation.
    Waiting {
        conversation_id: ConversationId,
        pid: u32,
        /// It sits between turns with nothing running, so stopping it loses no work. Sent
        /// again whenever that changes.
        #[serde(default)]
        idle: bool,
    },
    /// A turn was already running when this app took the conversation's agent over from
    /// the one it replaced; its events follow from where they were.
    Working {
        conversation_id: ConversationId,
    },
    /// What the user would likely send next, guessed once a turn they started has ended.
    Suggested {
        conversation_id: ConversationId,
        text: String,
    },
    /// A message the app this one replaced sent, which has not reached Claude yet. Its
    /// `Delivered` comes once it does.
    Queued {
        conversation_id: ConversationId,
        text: String,
        attachments: Vec<Attachment>,
    },
    /// A turn Claude Code began by itself starts, for this reason.
    Notice {
        conversation_id: ConversationId,
        text: String,
    },
    /// The conversation is being summarized.
    Compacting {
        conversation_id: ConversationId,
    },
    /// A request to the API failed and the CLI is waiting to try it again.
    Retrying {
        conversation_id: ConversationId,
        attempt: u32,
        max_retries: u32,
        /// Such as "overloaded (529)".
        error: String,
    },
    Compacted {
        conversation_id: ConversationId,
        compaction: Compaction,
    },
    /// The summary of the compaction just reported.
    CompactSummary {
        conversation_id: ConversationId,
        text: String,
    },
    /// A background call started or ended, possibly between turns.
    Background {
        conversation_id: ConversationId,
        call_id: CallId,
        background: Background,
        /// When it happened, in Unix milliseconds.
        #[serde(default)]
        at: Option<u64>,
    },
    Completed {
        conversation_id: ConversationId,
        is_error: bool,
        #[serde(default)]
        context: ContextUsage,
        #[serde(default)]
        time: Option<TurnTime>,
    },
    Quota(Quota),
    /// Asking for the usage windows failed, for this reason.
    QuotaUnavailable(String),
    Room(RoomEvent),
    /// The backend runs in another process, claudo on another computer or the daemon, and
    /// was reached, or lost: then `detail` says why. The ssh transport tries again, and once
    /// reached the frontend asks again for what it shows; the web page's does not.
    Connection {
        connected: bool,
        detail: String,
    },
    Error {
        /// The conversation it concerns, or `None` for the connection or the app.
        #[serde(default)]
        conversation_id: Option<ConversationId>,
        detail: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_sent_as_what_its_name_and_contents_say() {
        let file = |name: &str, bytes: &[u8]| Attachment::file(name.to_string(), bytes);
        assert_eq!(
            file("shot.PNG", &[0x89, 0x50]).unwrap().media_type,
            "image/png"
        );
        assert_eq!(
            file("paper.pdf", b"%PDF").unwrap().media_type,
            "application/pdf"
        );
        let notes = file("notes.md", b"# hi").unwrap();
        assert_eq!(notes.media_type, "text/plain");
        assert_eq!(notes.bytes().as_deref(), Some(&b"# hi"[..]));
        assert!(file("blob.bin", &[0xff, 0xfe, 0x00]).is_err());
    }

    const HOUR: u64 = 3600;
    const SESSION: u64 = 5 * HOUR;

    fn session(used: f32, left: u64) -> Standing {
        let now = 1_000_000;
        QuotaWindow {
            used,
            resets_at: now + left,
        }
        .standing(SESSION, now)
    }

    #[test]
    fn a_window_used_faster_than_it_passes_runs_out_before_its_reset() {
        let ahead = session(0.5, 4 * HOUR);
        assert_eq!(ahead.even, Some(0.2));
        assert_eq!(
            ahead.out_in,
            Some(HOUR),
            "half in an hour, the rest in another"
        );
        assert_eq!(
            session(0.4, SESSION / 2).out_in,
            None,
            "behind an even pace"
        );
        assert_eq!(
            session(0.05, SESSION - 120).out_in,
            None,
            "too early to judge"
        );
        assert_eq!(session(1.0, HOUR).out_in, None, "already used up");
        assert_eq!(
            session(0.5, 0),
            Standing {
                used: 0.0,
                left: None,
                even: None,
                out_in: None
            },
            "a window past its reset starts over"
        );
    }

    #[test]
    fn reset_spans_read_at_a_glance() {
        assert_eq!(span(30), "1 min");
        assert_eq!(span(45 * 60), "45 min");
        assert_eq!(span(4 * 3600 + 35 * 60), "4 h 35 min");
        assert_eq!(span(2 * 86_400 + 13 * 3600 + 59), "2 d 13 h");
    }
}
