<?php

namespace App\Support;

function slug(string $value): string
{
    return strtolower(trim($value));
}

function format_name(string $first, string $last): string
{
    return trim(slug($first) . ' ' . slug($last));
}
