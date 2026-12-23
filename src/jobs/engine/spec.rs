//! Shared resolved execution description for persistence and the supervisor.
use super::ExecutionSpec;
use crate::{report::wire, supervisor as p};
use std::time::Duration;

impl ExecutionSpec {
    pub fn wire_spec(&self) -> wire::Spec {
        let capture = |name: &str, cap: &crate::config::StreamCap| p::StreamPolicy {
            sink: if matches!(self.role, super::Role::Raw) && !self.playback {
                p::Sink::Forward(if name == "stdout" {
                    p::Stream::Stdout
                } else {
                    p::Stream::Stderr
                })
            } else {
                p::Sink::File(self.directory.join("out").join(name))
            },
            budget: cap.bytes.value,
            on_exceed: super::exceed(cap.policy),
            events: self.output_events,
        };
        let mut limits = Vec::new();
        if let Some(limit) = &self.resolved.limits.address_space {
            limits.push(p::LocalLimit::AddressSpace { bytes: limit.value });
        }
        if let Some(limit) = &self.resolved.limits.job_commit {
            limits.push(p::LocalLimit::JobCommit { bytes: limit.value });
        }
        if let Some(limit) = &self.resolved.limits.cgroup_memory {
            limits.push(p::LocalLimit::CgroupMemory { bytes: limit.value });
        }
        if let Some(limit) = &self.resolved.limits.sampled_memory {
            limits.push(p::LocalLimit::SampledMemory { bytes: limit.value });
        }
        if let Some(limit) = &self.resolved.limits.cgroup_pids {
            limits.push(p::LocalLimit::CgroupPids { tasks: limit.value });
        }
        if let Some(limit) = &self.resolved.limits.cpu_time {
            limits.push(p::LocalLimit::CpuTime {
                seconds: limit.value,
            });
        }
        wire::Spec {
            configuration_origins: self.resolved.plan.configuration_origins(),
            stage_input: self.stage_input.clone(),
            output_file: self.output_file.clone(),
            platform: super::super::persist::platform(),
            stage: self.stage,
            program: self.command.program.clone(),
            args: self.command.args.clone(),
            cwd: self.resolved.cwd.clone(),
            env: self.resolved.environment.clone(),
            stdin: if let Some(peer) = &self.connected_peer {
                wire::SpecStdin::Connected(peer.as_str().into())
            } else if self.playback {
                wire::SpecStdin::Playback
            } else if matches!(self.role, super::Role::Raw) {
                wire::SpecStdin::Forward
            } else {
                self.stdin
                    .clone()
                    .map_or(wire::SpecStdin::Null, wire::SpecStdin::File)
            },
            stdout: capture("stdout", &self.resolved.stdout),
            stderr: capture("stderr", &self.resolved.stderr),
            deadline_group: self.connected_peer.as_ref().map(|peer| {
                if matches!(
                    self.role,
                    super::Role::Test { .. } | super::Role::Session { .. }
                ) {
                    self.run.as_str().into_owned()
                } else {
                    peer.as_str().to_owned()
                }
            }),
            wall_deadline: Duration::from_millis(self.resolved.deadline.milliseconds.value),
            limits,
            measure: vec![
                p::MetricKind::PeakMemory,
                p::MetricKind::PeakRss,
                p::MetricKind::CpuTime,
            ],
        }
    }

    /// Length-prefixed binary fields in E §2 declaration order. Integers and
    /// list lengths are little-endian u64; enum tags are length-prefixed tokens.
    /// Native Windows strings use little-endian WTF-16 code units.
    pub fn spec_digest(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        fn bytes(hash: &mut Sha256, value: &[u8]) {
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value);
        }
        fn native(hash: &mut Sha256, value: &std::ffi::OsStr) {
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStrExt;
                let value: Vec<_> = value.encode_wide().flat_map(u16::to_le_bytes).collect();
                bytes(hash, &value);
            }
            #[cfg(not(windows))]
            {
                bytes(hash, &wire::native_bytes(value));
            }
        }
        let spec = self.wire_spec();
        let mut hash = Sha256::new();
        bytes(
            &mut hash,
            match spec.stage {
                super::Stage::Generator => b"generator",
                super::Stage::Brute => b"brute",
                super::Stage::Build => b"build",
                super::Stage::Run => b"run",
                super::Stage::Command => b"command",
                super::Stage::Hook => b"hook",
                super::Stage::Checker => b"checker",
                super::Stage::Validator => b"validator",
                super::Stage::Interactor => b"interactor",
                super::Stage::Bridge => b"bridge",
                super::Stage::SubmitProbe => b"submit_probe",
                super::Stage::Submit => b"submit",
            },
        );
        native(&mut hash, spec.program.as_os_str());
        hash.update((spec.args.len() as u64).to_le_bytes());
        for arg in &spec.args {
            native(&mut hash, arg);
        }
        native(&mut hash, spec.cwd.as_os_str());
        hash.update((spec.env.len() as u64).to_le_bytes());
        for (name, value) in &spec.env {
            native(&mut hash, name);
            native(&mut hash, value);
        }
        match &spec.stdin {
            wire::SpecStdin::Null => bytes(&mut hash, b"null"),
            wire::SpecStdin::Forward => bytes(&mut hash, b"forward"),
            wire::SpecStdin::Playback => bytes(&mut hash, b"playback"),
            wire::SpecStdin::Connected(peer) => {
                bytes(&mut hash, b"connected");
                bytes(&mut hash, peer.as_bytes());
            }
            wire::SpecStdin::File(path) => {
                bytes(&mut hash, b"file");
                native(&mut hash, path.as_os_str());
            }
        }
        for (index, stream) in [&spec.stdout, &spec.stderr].into_iter().enumerate() {
            if let Some(peer) = self.connected_peer.as_ref().filter(|_| index == 0) {
                bytes(&mut hash, b"connected");
                bytes(&mut hash, peer.as_str().as_bytes());
            } else {
                match &stream.sink {
                    p::Sink::File(path) => {
                        bytes(&mut hash, b"file");
                        native(&mut hash, path.as_os_str());
                    }
                    p::Sink::Forward(stream) => {
                        bytes(&mut hash, b"forward");
                        bytes(
                            &mut hash,
                            match stream {
                                p::Stream::Stdout => b"stdout",
                                p::Stream::Stderr => b"stderr",
                            },
                        );
                    }
                    p::Sink::Discard => bytes(&mut hash, b"discard"),
                    p::Sink::Memory => bytes(&mut hash, b"memory"),
                }
            }
            hash.update(stream.budget.to_le_bytes());
            bytes(
                &mut hash,
                match stream.on_exceed {
                    p::Exceed::Kill => b"kill",
                    p::Exceed::Discard => b"discard",
                },
            );
            hash.update([u8::from(stream.events)]);
        }
        hash.update(
            self.resolved
                .deadline
                .milliseconds
                .value
                .saturating_mul(1000)
                .to_le_bytes(),
        );
        match &spec.deadline_group {
            Some(group) => {
                bytes(&mut hash, b"some");
                bytes(&mut hash, group.as_bytes());
            }
            None => bytes(&mut hash, b"none"),
        }
        hash.update((spec.limits.len() as u64).to_le_bytes());
        for limit in spec.limits {
            let (tag, value): (&[u8], _) = match limit {
                p::LocalLimit::AddressSpace { bytes } => (b"address_space", bytes),
                p::LocalLimit::JobCommit { bytes } => (b"job_commit", bytes),
                p::LocalLimit::CgroupMemory { bytes } => (b"cgroup_memory", bytes),
                p::LocalLimit::SampledMemory { bytes } => (b"sampled_memory", bytes),
                p::LocalLimit::CgroupPids { tasks } => (b"cgroup_pids", tasks),
                p::LocalLimit::CpuTime { seconds } => (b"cpu_time", seconds),
            };
            bytes(&mut hash, tag);
            hash.update(value.to_le_bytes());
        }
        hash.update((spec.measure.len() as u64).to_le_bytes());
        for metric in spec.measure {
            bytes(
                &mut hash,
                match metric {
                    p::MetricKind::PeakRss => b"peak_rss",
                    p::MetricKind::CpuTime => b"cpu_time",
                    p::MetricKind::PeakWorkingSet => b"peak_working_set",
                    p::MetricKind::PeakJobCommit => b"peak_job_commit",
                    p::MetricKind::ProcessLifetime => b"process_lifetime",
                    p::MetricKind::PeakMemory => b"peak_memory",
                },
            );
        }
        match &self.stage_input {
            None => bytes(&mut hash, b"none"),
            Some(input) => {
                bytes(&mut hash, b"some");
                native(&mut hash, &input.name);
                native(&mut hash, input.source.as_os_str());
            }
        }
        match &self.output_file {
            None => bytes(&mut hash, b"none"),
            Some(output) => {
                bytes(&mut hash, b"some");
                native(&mut hash, &output.name);
                hash.update(output.budget.to_le_bytes());
            }
        }
        // Host evidence extends the binary spec after the execution fields.
        bytes(&mut hash, std::env::consts::OS.as_bytes());
        bytes(&mut hash, std::env::consts::ARCH.as_bytes());
        hash.finalize().into()
    }
}
