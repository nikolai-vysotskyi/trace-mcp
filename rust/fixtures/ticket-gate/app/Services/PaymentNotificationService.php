<?php

namespace App\Services;

class PaymentNotificationService
{
    public function handle(string $event, array $payload): void
    {
        if ($event === 'subscription_renewal') {
            $this->notifyRenewal($payload);
            return;
        }
        $this->notifyOther($event, $payload);
    }

    public function notifyRenewal(array $payload): void
    {
        logger()->info('subscription renewal', $payload);
    }

    public function notifyOther(string $event, array $payload): void
    {
        logger()->info('subscription event', [$event, $payload]);
    }
}
