<?php
// The new period has the right dates, the others keep theirs, and the assistant tool and a test know it.
namespace Illuminate\Support {
    class Carbon extends \DateTimeImmutable
    {
        public function subDays(int $n): static
        {
            return $this->modify("-$n days");
        }
        public function subYear(): static
        {
            return $this->modify('-1 year');
        }
        public function subYears(int $n): static
        {
            return $this->modify("-$n years");
        }
    }
}

namespace {
    const NOW = '2026-06-30 12:00:00';
    function now(): Illuminate\Support\Carbon
    {
        return new Illuminate\Support\Carbon(NOW);
    }
    $repo = $argv[1];
    require $repo . '/app/Enums/ListeningPeriod.php';
    $fail = static function (string $message): never {
        fwrite(STDERR, $message . "\n");
        exit(1);
    };
    foreach (['quarter' => [90, 180], 'week' => [7, 14], 'month' => [30, 60]] as $value => [$start, $previous]) {
        $period = App\Enums\ListeningPeriod::tryFrom($value) ?? $fail("no period '$value'");
        if ($period->startsAt() != now()->subDays($start) || $period->previousStartsAt() != now()->subDays($previous)) {
            $fail("wrong dates for '$value'");
        }
    }
    if (App\Enums\ListeningPeriod::ALL_TIME->startsAt() !== null) {
        $fail('all time must have no start');
    }
    if (stripos(file_get_contents($repo . '/app/Ai/Tools/GetListeningStats.php'), 'quarter') === false) {
        $fail('the assistant tool still describes the old list of periods');
    }
    $test = $repo . '/tests/Unit/Enums/ListeningPeriodTest.php';
    if (!is_file($test) || stripos(file_get_contents($test), 'quarter') === false) {
        $fail('no unit test for the new period');
    }
    exec('php -l ' . escapeshellarg($test) . ' 2>&1', $out, $code);
    if ($code !== 0) {
        $fail(implode("\n", $out));
    }
}
