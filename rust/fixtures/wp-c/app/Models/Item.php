<?php

namespace App\Models;

use App\Support\helpers;

class Item
{
    private int $quantity;

    public function __construct(int $quantity)
    {
        $this->quantity = $quantity;
    }

    #[Route('/items')]
    public function price(int $unitCents): int
    {
        return $this->quantity * $unitCents;
    }

    private function label(): string
    {
        return 'item';
    }
}

function make_item(int $qty): Item
{
    return new Item($qty);
}
