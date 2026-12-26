pub mod envelope;
pub mod framing;
pub mod messages;

pub use envelope::{current_unix_ms, Envelope, MessageKind};
pub use framing::{
    drain_raw_stream, drain_raw_stream_digest, read_envelope, write_envelope, write_raw_stream,
    write_raw_stream_digest, MAX_ENVELOPE_SIZE,
};
pub use messages::{
    AgentRole, AuthChallengePayload, AuthProofPayload, AuthResultPayload, BenchmarkEchoPayload,
    BenchmarkEchoReplyPayload, CancelJobPayload, HeartbeatPayload, HelloPayload,
    JobAcceptedPayload, JobCancelledPayload, JobErrorPayload, JobLimits, JobProgressPayload,
    JobRejectedPayload, JobRequirements, JobStartedPayload, PluginRemovePayload,
    PluginSyncAckPayload, PluginSyncBeginPayload, PluginSyncChunkPayload,
    PluginSyncCompletePayload, ResultChunkPayload, ResultManifestPayload,
    RpcControlRequestPayload, RpcControlResponsePayload, RpcTunnelClosePayload,
    RpcTunnelDataPayload, RpcTunnelOpenRequestPayload, RpcTunnelOpenResponsePayload,
    SubmitJobPayload,
};
