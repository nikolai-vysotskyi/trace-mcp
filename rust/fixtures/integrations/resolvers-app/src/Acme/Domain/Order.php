<?php

namespace Acme\Domain;

use Acme\Domain\Money;

class Order
{
    public function total(): Money
    {
        return new Money(10);
    }
}
