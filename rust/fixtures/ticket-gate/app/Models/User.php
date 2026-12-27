<?php

namespace App\Models;

class User
{
    public function isPaid(): bool
    {
        return $this->subscription_status === 'active';
    }

    public function isAdmin(): bool
    {
        return $this->role === 'admin';
    }
}
