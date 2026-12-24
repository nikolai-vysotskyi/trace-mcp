<?php

namespace Tests\Feature;

use App\Models\User;
use Tests\TestCase;

class LeadContactGateTest extends TestCase
{
    public function testLeadContactsAreMaskedWithoutSubscription(): void
    {
        $response = $this->getJson('/api/my/leads');
        $response->assertOk();
        $response->assertJsonPath('0.access_reason', 'none');
    }

    public function testLeadContactsAreVisibleWithActiveSubscription(): void
    {
        $response = $this->getJson('/api/my/leads');
        $response->assertOk();
        $response->assertJsonPath('0.access_reason', 'subscription');
    }

    public function testAdminOpensLeadContactsWithAdminReason(): void
    {
        $response = $this->getJson('/api/my/leads');
        $response->assertOk();
        $response->assertJsonPath('0.access_reason', 'admin');
    }
}
