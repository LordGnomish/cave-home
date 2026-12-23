# SPDX-License-Identifier: Apache-2.0
# A plug or a lamp with Tasmota, as its public documentation describes it: it
# connects with what a person has entered, says that it is there, answers what
# it is asked about itself, and does what it is told. When the connection
# breaks off it comes back.
#
#   perl tasmota.pl <host> <password> <topic> <name> <last byte of its address> [dimmer]
#
# Its output is in the file /trial/<topic>.is, "ON" or "OFF". USR1 is somebody
# who presses its button.
use strict;
use warnings;
use Socket;

my ($host, $password, $topic, $name, $byte, $dimmer) = @ARGV;
my $address = "00:00:5E:00:53:$byte";    # one for documentation (RFC 9542)
my $is_on = 0;
my $pressed = 0;
$SIG{USR1} = sub { $pressed = 1 };
$SIG{PIPE} = 'IGNORE';
my $home;

sub text { pack 'n/a*', $_[0] }

# MQTT 3.1.1: the first byte, the length, the rest.
sub packet {
    my ($first, $rest) = @_;
    my ($length, $left) = ('', length $rest);
    do {
        my $part = $left % 128;
        $left = int($left / 128);
        $length .= chr($left ? $part | 128 : $part);
    } while $left;
    syswrite $home, chr($first) . $length . $rest;
}

sub says { packet($_[2] ? 0x31 : 0x30, text($_[0]) . $_[1]) }
sub word { $is_on ? 'ON' : 'OFF' }

sub power {
    open my $file, '>', "/trial/$topic.is" or die "$!";
    print $file word();
    close $file;
    says("stat/$topic/RESULT", '{"POWER":"' . word() . '"}');
    says("stat/$topic/POWER", word());
}

sub answer {
    my ($command, $value) = @_;
    $command = uc $command;
    if ($command =~ /^POWER1?$/ && $value =~ /^[01]$/) {
        $is_on = $value;
        return power();
    }
    my $state = '"POWER":"' . word() . '"' . ($dimmer ? ',"Dimmer":40' : '');
    my %answers = (
        'STATUS '        => [STATUS   => qq({"Status":{"FriendlyName":["$name"]}})],
        'STATUS 2'       => [STATUS2  => '{"StatusFWR":{"Version":"12.4.0(home)"}}'],
        'STATUS 5'       => [STATUS5  => qq({"StatusNET":{"Mac":"$address"}})],
        'STATUS 11'      => [STATUS11 => qq({"StatusSTS":{$state}})],
        'DEVICENAME '    => [RESULT   => qq({"DeviceName":"$name"})],
        'FRIENDLYNAME1 ' => [RESULT   => qq({"FriendlyName1":"$name"})],
        'STATETEXT1 '    => [RESULT   => '{"StateText1":"OFF"}'],
        'STATETEXT2 '    => [RESULT   => '{"StateText2":"ON"}'],
    );
    my $answer = $answers{"$command $value"} || [RESULT => '{"Command":"Unknown"}'];
    says("stat/$topic/$answer->[0]", $answer->[1]);
}

# So many bytes, or nothing when the connection has ended.
sub bytes {
    my ($count) = @_;
    my $read = '';
    while (length $read < $count) {
        my $ready = '';
        vec($ready, fileno($home), 1) = 1;
        my $found = select $ready, undef, undef, 10;
        if ($pressed) {
            $pressed = 0;
            $is_on = !$is_on;
            power();
        }
        next if $found < 0;
        if ($found == 0) { packet(0xC0, ''); next }    # it is still there
        sysread($home, $read, $count - length $read, length $read) or return;
    }
    return $read;
}

sub hears {
    defined(my $first = bytes(1)) or return;
    my ($length, $times) = (0, 1);
    while (1) {
        defined(my $part = bytes(1)) or return;
        $length += (ord($part) & 127) * $times;
        $times *= 128;
        last if ord($part) < 128;
    }
    defined(my $rest = bytes($length)) or return;
    return (ord $first, $rest);
}

while (1) {
    socket $home, PF_INET, SOCK_STREAM, 0 or die "$!";
    if (connect $home, pack_sockaddr_in(1883, inet_aton($host))) {
        # Name, password, a last will that is kept, a clean session.
        packet(0x10, text('MQTT') . pack('CCn', 4, 0xEE, 30) . text("DVES_$topic")
            . text("tele/$topic/LWT") . text('Offline') . text('home') . text($password));
        my ($first, $rest) = hears();
        if (defined $first && $first == 0x20 && $rest eq "\0\0") {
            says("tele/$topic/LWT", 'Online', 1);
            packet(0x82, pack('n', 1) . text("cmnd/$topic/#") . "\0");
            power();
            while (($first, $rest) = hears()) {
                next if !defined $first || ($first & 0xF0) != 0x30;
                my ($where, $value) = unpack 'n/a* a*', $rest;
                answer($where =~ m{([^/]*)$}, $value);
            }
        }
    }
    close $home;
    sleep 1;
}
