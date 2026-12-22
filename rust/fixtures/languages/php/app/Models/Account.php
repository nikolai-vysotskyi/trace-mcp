<?php

namespace App\Models;

use App\Contracts\Notifiable;
use App\Support\LoggerInterface;

class Account
{
    public const string STATUS_ACTIVE = 'active';
    protected static ?int $retries = 0;
    private readonly Profile $profile;

    public function __construct(
        private string $email,
        public readonly LoggerInterface $logger,
    ) {
    }

    public function activate(): void
    {
        $this->retries = 0;
    }
}
