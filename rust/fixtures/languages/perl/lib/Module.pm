package My::Module;

use strict;
use warnings;
use Data::Dumper;
require "lib/helper.pl";

sub process_data {
  my ($arg) = @_;
  return $arg;
}

sub helper {
  return 1;
}

1;
