<?php

namespace App\Support;

function format_money(float $value): string
{
    return '$' . number_format($value, 2);
}
