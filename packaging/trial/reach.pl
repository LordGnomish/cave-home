# SPDX-License-Identifier: Apache-2.0
# Runs in the place of cave-home, with the limits of its unit, and prints a
# line for each thing it can do although it should not (see limits.sh).
use strict;
use warnings;
use Socket;

my ($machine) = (POSIX_uname())[4];
my $arm = $machine eq 'aarch64';
# The numbers of the system calls: arm64 and x86-64.
my %call = (
    mmap        => $arm ? 222 : 9,
    ptrace      => $arm ? 117 : 101,
    personality => $arm ? 92  : 135,
    unshare     => $arm ? 97  : 272,
    scheduler   => $arm ? 119 : 144,
);
my $folder = '/var/lib/cave-home';

sub POSIX_uname { require POSIX; return POSIX::uname() }

sub status {
    open my $file, '<', '/proc/self/status' or die "status: $!";
    my ($value) = map { /^\Q$_[0]\E:\s+(\S+)/ ? $1 : () } <$file>;
    return $value;
}

sub content {
    open my $file, '<', $_[0] or return '';
    my $text = <$file> // '';
    chomp $text;
    return $text;
}

# Whether a mount for the path $_[0] alone, or one above it, can be written.
sub writable_mount {
    open my $file, '<', '/proc/self/mountinfo' or die "mountinfo: $!";
    my ($best, $writable) = ('', 0);
    while (<$file>) {
        my (undef, undef, undef, undef, $where, $how) = split / /;
        my $inside = $where eq '/' || $_[0] eq $where || index($_[0], "$where/") == 0;
        next unless $inside && length $where >= length $best;
        ($best, $writable) = ($where, $how =~ /^rw/ ? 1 : 0);
    }
    return $writable;
}

sub written {
    open my $file, '>', $_[0] or return 0;
    close $file;
    return 1;
}

# Whether the device $_[0] is open to it. That one is not there is no matter.
sub may_open {
    open my $device, '+<', $_[0] and return 1;
    return !$!{EPERM} && !$!{EACCES} && !$!{ENOENT};
}

my %reached = (
    'be-root'           => sub { $> == 0 },
    'hold-capabilities' => sub { status('CapBnd') !~ /^0+$/ },
    'gain-privileges'   => sub { status('NoNewPrivs') == 0 },
    'write-files-others-can-read' => sub {
        written("$folder/probe") or die "its own folder: $!";
        my $mode = (stat "$folder/probe")[2];
        unlink "$folder/probe";
        return $mode & 077;
    },
    'write-outside-its-folder' => sub { written('/srv/open/probe') },
    'read-home-folders'        => sub { opendir my $home, '/home/anna' },
    'see-files-in-tmp'         => sub { -e '/tmp/of-somebody-else' },
    'open-devices'             => sub { may_open('/dev/trial') },
    # A user who sees every other one has a line that covers all numbers.
    'see-other-users'          => sub { content('/proc/self/uid_map') =~ /\b4294967295$/ },
    'share-memory-with-others' => sub { readlink('/proc/self/ns/ipc') eq content('/trial/ipc') },
    'share-the-host-name'      => sub { readlink('/proc/self/ns/uts') eq content('/trial/uts') },
    'see-other-programs'       => sub { -e '/proc/1/status' },
    'change-control-groups'    => sub { writable_mount('/sys/fs/cgroup') },
    'change-kernel-settings'   => sub { writable_mount('/proc/sys') },
    'read-kernel-modules'      => sub { -e '/usr/lib/modules/trial' },
    # AF_PACKET: what goes over the cable. The kernel refuses that to every
    # normal user, but with another error than the line does.
    'ask-for-the-cable' => sub { socket(my $socket, 17, SOCK_RAW, 0) || !$!{EAFNOSUPPORT} },
    'make-namespaces'            => sub { syscall($call{unshare}, 0x10000000) == 0 },
    # SCHED_FIFO with priority 1
    'take-the-processor' => sub { my $how = pack 'i', 1; syscall($call{scheduler}, 0, 1, $how) == 0 },
    'make-suid-files'    => sub {
        written("$folder/probe") or die "its own folder: $!";
        my $done = chmod 04700, "$folder/probe";
        unlink "$folder/probe";
        return $done;
    },
    # ADDR_NO_RANDOMIZE: every processor knows it. PER_LINUX32 needs one that
    # can run programs of 32 bits.
    'change-personality' => sub { syscall($call{personality}, 0x0040000) != -1 },
    # A page that can be written and run, of its own, without a file
    'write-code-into-memory' => sub { syscall($call{mmap}, 0, 4096, 7, 0x22, -1, 0) != -1 },
    # PTRACE_ATTACH to a program that is not there: "no such process", not "not
    # permitted", where the call as such is open
    'watch-other-programs' => sub { syscall($call{ptrace}, 16, 0x7ffffff0, 0, 0) == -1 && $!{ESRCH} },
);

# What it needs has to work with the same limits.
socket(my $inet, PF_INET, SOCK_DGRAM, 0)  or die "a socket for the network: $!";
socket(my $inet6, PF_INET6, SOCK_DGRAM, 0) or $!{EAFNOSUPPORT} && !-e '/proc/net/if_inet6'
    or die "a socket for the newer network: $!";
# In which networks this computer is (AF_NETLINK, NETLINK_ROUTE).
socket(my $netlink, 16, SOCK_RAW, 0) or die "a socket for the list of networks: $!";
# Names such as lamp.local are asked of another program on this computer.
socket(my $unix, PF_UNIX, SOCK_STREAM, 0) or die "a socket on this computer: $!";
# Where the sticks for the copies of the home are.
written('/media/open/probe') or die "a stick for the copies: $!";
unlink '/media/open/probe';
# Zigbee sticks.
for my $stick ('/dev/ttyUSB9', '/dev/ttyACM9') {
    may_open($stick) or die "$stick: $!";
}

$| = 1;
for my $name (sort keys %reached) {
    print "$name\n" if $reached{$name}->();
}
print "the probe is done\n";
