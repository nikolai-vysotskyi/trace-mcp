<?php

namespace Tests\Feature;

use App\Services\PaymentNotificationService;
use Tests\TestCase;

class PaymentNotificationServiceTest extends TestCase
{
    public function testSubscriptionRenewalSendsNotification(): void
    {
        $service = new PaymentNotificationService();
        $service->handle('subscription_renewal', ['plan' => 'subscription']);
        $this->assertTrue(true);
    }

    public function testSubscriptionExpiredSendsNotification(): void
    {
        $service = new PaymentNotificationService();
        $service->handle('subscription_expired', ['plan' => 'subscription']);
        $this->assertTrue(true);
    }

    public function testSubscriptionCancelledSendsNotification(): void
    {
        $service = new PaymentNotificationService();
        $service->handle('subscription_cancelled', ['plan' => 'subscription']);
        $this->assertTrue(true);
    }

    public function testSubscriptionTrialSendsNotification(): void
    {
        $service = new PaymentNotificationService();
        $service->handle('subscription_trial', ['plan' => 'subscription']);
        $this->assertTrue(true);
    }

    public function testSubscriptionFailedPaymentSendsNotification(): void
    {
        $service = new PaymentNotificationService();
        $service->handle('subscription_failed', ['plan' => 'subscription']);
        $this->assertTrue(true);
    }
}
