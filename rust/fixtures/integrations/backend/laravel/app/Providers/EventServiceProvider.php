<?php

namespace App\Providers;

use App\Events\UserCreated;
use App\Listeners\SendUserNotification;

class EventServiceProvider extends ServiceProvider
{
    protected $listen = [
        UserCreated::class => [
            SendUserNotification::class,
        ],
    ];
}
