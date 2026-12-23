# SPDX-License-Identifier: Apache-2.0
# A device of the household: it signs in as `home` with the password in the
# first argument (MQTT 3.1.1, CONNECT and CONNACK). It ends with 0 if the home
# lets it in.
use strict;
use warnings;
use Socket;

my $text = sub { pack('n/a*', $_[0]) };
my $rest = $text->('MQTT') . pack('CCn', 4, 0xC2, 30)
    . $text->('trial') . $text->('home') . $text->($ARGV[0]);
socket(my $home, PF_INET, SOCK_STREAM, 0) or die "socket: $!\n";
connect($home, pack_sockaddr_in(1883, inet_aton('127.0.0.1'))) or die "connect: $!\n";
syswrite($home, pack('CC', 0x10, length $rest) . $rest);
alarm 5;
my $answer = '';
while (length $answer < 4) {
    sysread($home, $answer, 4 - length $answer, length $answer) or exit 1;
}
exit(unpack('H*', $answer) eq '20020000' ? 0 : 1);
