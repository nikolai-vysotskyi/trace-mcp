<?php
// German articles move to the end; other titles and the existing articles do not change.
namespace Illuminate\Support {
    class Str
    {
        public static function ucfirst(string $s): string
        {
            return mb_strtoupper(mb_substr($s, 0, 1)) . mb_substr($s, 1);
        }
        public static function substr(string $s, int $start, ?int $length = null): string
        {
            return mb_substr($s, $start, $length);
        }
        public static function trim(string $s): string
        {
            return trim($s);
        }
        public static function __callStatic(string $name, array $args): mixed
        {
            return ('mb_' . $name)(...$args);
        }
    }
}

namespace {
    require $argv[1] . '/app/Helpers/SortTitle.php';
    $cases = [
        'Der Kommissar' => 'Kommissar, Der',
        'Die Mannschaft' => 'Mannschaft, Die',
        'das model' => 'Model, das',
        'The Song' => 'Song, The',
        'La Bamba' => 'Bamba, La',
        'Diesel' => 'Diesel',
        'Dasein' => 'Dasein',
        'Der' => 'Der',
    ];
    foreach ($cases as $title => $expected) {
        $got = App\Helpers\SortTitle::fromTitle($title);
        if ($got !== $expected) {
            fwrite(STDERR, "$title: got '$got', expected '$expected'\n");
            exit(1);
        }
    }
}
