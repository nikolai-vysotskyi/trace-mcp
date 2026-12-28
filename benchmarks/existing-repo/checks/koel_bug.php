<?php
// LRC lines come out in time order, ties keep the tag's order, malformed entries are still skipped.
namespace Illuminate\Support {
    class Arr
    {
        public static function get(mixed $a, string|int $key, mixed $default = null): mixed
        {
            return is_array($a) && array_key_exists($key, $a) ? $a[$key] : $default;
        }
        public static function wrap(mixed $v): array
        {
            return $v === null ? [] : (is_array($v) ? $v : [$v]);
        }
        public static function sort(array $a, callable $by): array
        {
            uasort($a, static fn ($x, $y) => $by($x) <=> $by($y));
            return $a;
        }
        public static function map(array $a, callable $fn): array
        {
            return array_map($fn, $a, array_keys($a));
        }
        public static function pluck(array $a, string $key): array
        {
            return array_column($a, $key);
        }
    }
    class Collection
    {
        public function __construct(private array $items)
        {
        }
        public function sortBy(callable|string|int $by): self
        {
            $get = is_callable($by) && !is_string($by) ? $by : static fn ($x) => $x[$by];
            uasort($this->items, static fn ($x, $y) => $get($x) <=> $get($y));
            return $this;
        }
        public function sortKeys(): self
        {
            ksort($this->items);
            return $this;
        }
        public function map(callable $fn): self
        {
            return new self(array_map($fn, $this->items));
        }
        public function pluck(string|int $key): self
        {
            return new self(array_column($this->items, $key));
        }
        public function flatten(): self
        {
            $out = [];
            array_walk_recursive($this->items, static function ($v) use (&$out): void {
                $out[] = $v;
            });
            return new self($out);
        }
        public function values(): self
        {
            return new self(array_values($this->items));
        }
        public function all(): array
        {
            return $this->items;
        }
        public function toArray(): array
        {
            return $this->items;
        }
        public function implode(string $glue): string
        {
            return implode($glue, $this->items);
        }
    }
}

namespace App\Helpers\Encoding {
    class TagFixer
    {
        public static function fix(string $s): string
        {
            return $s;
        }
    }
}

namespace {
    function collect(array $items = []): Illuminate\Support\Collection
    {
        return new Illuminate\Support\Collection($items);
    }
    require $argv[1] . '/app/Helpers/SyncedLyricsConverter.php';
    $convert = static fn (array $lyrics): string => App\Helpers\SyncedLyricsConverter::fromSyltFrames([
        ['timestampformat' => 2, 'lyrics' => $lyrics],
    ]);
    $line = static fn (?int $at, string $text): array => ['timestamp' => $at, 'data' => $text];
    $cases = [
        [[$line(3000, 'c'), $line(1000, 'a'), $line(2000, 'b')], "[00:01.00]a\n[00:02.00]b\n[00:03.00]c"],
        [[$line(1000, 'first'), $line(500, 'zero'), $line(1000, 'second')], "[00:00.50]zero\n[00:01.00]first\n[00:01.00]second"],
        [[$line(null, 'intro'), $line(9000, 'z'), $line(null, 'bad'), $line(4000, 'y')], "[00:00.00]intro\n[00:04.00]y\n[00:09.00]z"],
        [[$line(6000000, 'late'), $line(599990, 'early')], "[09:59.99]early\n[100:00.00]late"],
    ];
    foreach ($cases as [$lyrics, $expected]) {
        $got = $convert($lyrics);
        if ($got !== $expected) {
            fwrite(STDERR, "got:\n$got\nexpected:\n$expected\n");
            exit(1);
        }
    }
}
