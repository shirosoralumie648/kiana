//! Linux seccomp-BPF defense in depth for restricted launches.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use seccompiler::{
    BpfProgram, BpfProgramRef, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
    SeccompFilter, SeccompRule,
};

use crate::SandboxError;

/// Compile the default sandbox filter for the running Linux architecture.
pub fn compile(network_access: bool) -> Result<BpfProgram, SandboxError> {
    compile_for_backend(network_access, false, false)
        .map_err(|error| SandboxError::Seccomp(io::Error::other(error)))
}

pub(crate) fn compile_landlock(network_access: bool) -> Result<BpfProgram, SandboxError> {
    // Landlock path rules do not mediate connections to filesystem Unix sockets.
    compile_for_backend(network_access, true, false)
        .map_err(|error| SandboxError::Seccomp(io::Error::other(error)))
}

fn compile_for_backend(
    network_access: bool,
    forbid_unix_socket: bool,
    managed_proxy: bool,
) -> Result<BpfProgram, seccompiler::BackendError> {
    let mut rules = BTreeMap::new();
    for syscall in [
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
        libc::SYS_bpf,
        libc::SYS_kexec_load,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_pivot_root,
        libc::SYS_mount_setattr,
        libc::SYS_open_tree,
        libc::SYS_move_mount,
        libc::SYS_fsopen,
        libc::SYS_fsconfig,
        libc::SYS_fsmount,
        libc::SYS_fspick,
        libc::SYS_open_by_handle_at,
        libc::SYS_request_key,
    ] {
        add_rules(&mut rules, syscall, Vec::new());
    }
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    add_rules(&mut rules, libc::SYS_kexec_file_load, Vec::new());

    // Always block AF_VSOCK, which is independent of the sandbox's IP network namespace.
    let denied_family = if network_access {
        socket_rule(SeccompCmpOp::Eq, libc::AF_VSOCK)?
    } else {
        socket_rule(SeccompCmpOp::Ne, libc::AF_UNIX)?
    };
    let mut socket_rules = vec![denied_family.clone()];
    if forbid_unix_socket {
        socket_rules.push(socket_rule(SeccompCmpOp::Eq, libc::AF_UNIX)?);
    }
    add_rules(&mut rules, libc::SYS_socket, socket_rules);
    add_rules(&mut rules, libc::SYS_socketpair, vec![denied_family]);
    if managed_proxy {
        // The process has its own loopback-only netns. Only IPv4 TCP can reach the
        // proxy, and no Unix socket or UDP can reach a host resolver or service.
        let forbidden = vec![
            socket_rule(SeccompCmpOp::Ne, libc::AF_INET)?,
            SeccompRule::new(vec![SeccompCondition::new(
                1,
                SeccompCmpArgLen::Dword,
                SeccompCmpOp::MaskedEq(0xf),
                0,
            )?])?,
        ];
        let mut socket_rules = forbidden;
        for socket_type in 2..=15 {
            socket_rules.push(SeccompRule::new(vec![SeccompCondition::new(
                1,
                SeccompCmpArgLen::Dword,
                SeccompCmpOp::MaskedEq(0xf),
                socket_type,
            )?])?);
        }
        add_rules(&mut rules, libc::SYS_socket, socket_rules);
        add_rules(&mut rules, libc::SYS_socketpair, Vec::new());
    } else if !network_access {
        add_rules(&mut rules, libc::SYS_connect, Vec::new());
    }

    SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()
}

fn socket_rule(op: SeccompCmpOp, family: i32) -> Result<SeccompRule, seccompiler::BackendError> {
    SeccompRule::new(vec![SeccompCondition::new(
        0,
        SeccompCmpArgLen::Dword,
        op,
        family as u64,
    )?])
}

fn add_rules(
    rules: &mut BTreeMap<i64, Vec<SeccompRule>>,
    syscall: libc::c_long,
    rule: Vec<SeccompRule>,
) {
    // seccompiler rejects a different audit architecture, which covers i386 socketcall.
    // x32 shares AUDIT_ARCH_X86_64 and uses both flagged and alternate syscall numbers.
    #[cfg(target_arch = "x86_64")]
    {
        const X32_BIT: i64 = 0x4000_0000;
        rules.insert(syscall | X32_BIT, rule.clone());
        let x32 = match syscall {
            libc::SYS_ptrace => Some(521),
            libc::SYS_kexec_load => Some(528),
            libc::SYS_process_vm_readv => Some(539),
            libc::SYS_process_vm_writev => Some(540),
            _ => None,
        };
        if let Some(x32) = x32 {
            rules.insert(x32 | X32_BIT, rule.clone());
            // Older kernels also recognized these without the x32 marker.
            rules.insert(x32, rule.clone());
        }
    }
    rules.insert(syscall, rule);
}

/// Install a compiled filter on the calling thread and its descendants.
/// Call this only from the process intended to run the restricted workload.
pub fn apply(program: BpfProgramRef<'_>) -> Result<(), SandboxError> {
    apply_in_child(program).map_err(SandboxError::Seccomp)
}

pub(crate) fn apply_in_child(program: BpfProgramRef<'_>) -> io::Result<()> {
    seccompiler::apply_filter(program).map_err(|error| match error {
        seccompiler::Error::Prctl(error) | seccompiler::Error::Seccomp(error) => error,
        // Use a raw errno so the post-fork failure path does not allocate.
        _ => io::Error::from_raw_os_error(libc::EINVAL),
    })
}

pub(crate) fn bwrap_filter(network_access: bool) -> Result<OwnedFd, SandboxError> {
    let program = compile(network_access)?;
    filter_descriptor(&program).map_err(SandboxError::Seccomp)
}

pub(crate) fn managed_proxy_filter() -> Result<OwnedFd, SandboxError> {
    let filter = compile_for_backend(false, true, true)
        .map_err(|error| SandboxError::Seccomp(io::Error::other(error)))?;
    filter_descriptor(&filter).map_err(SandboxError::Seccomp)
}

fn filter_descriptor(program: BpfProgramRef<'_>) -> io::Result<OwnedFd> {
    // SAFETY: the name has static NUL-terminated storage. A successful call transfers the fd.
    let fd = unsafe {
        libc::memfd_create(
            c"kiana-seccomp".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: this scope owns the open descriptor returned above.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let mut bytes = Vec::with_capacity(8 * program.len());
    for instruction in program {
        bytes.extend(instruction.code.to_ne_bytes());
        bytes.extend([instruction.jt, instruction.jf]);
        bytes.extend(instruction.k.to_ne_bytes());
    }
    file.write_all(&bytes)?;
    file.rewind()?;
    // SAFETY: file is live, and F_ADD_SEALS only changes its permitted operations.
    if unsafe {
        libc::fcntl(
            file.as_raw_fd(),
            libc::F_ADD_SEALS,
            libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL,
        )
    } == -1
    {
        return Err(io::Error::last_os_error());
    }
    // Keep the descriptor away from the relay shell's status and stdin descriptors.
    // SAFETY: F_DUPFD_CLOEXEC returns a new owned descriptor on success.
    let descriptor = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
    if descriptor == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful duplication above transferred ownership to this scope.
    Ok(unsafe { OwnedFd::from_raw_fd(descriptor) })
}
