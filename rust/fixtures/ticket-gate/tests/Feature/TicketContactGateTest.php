<?php

namespace Tests\Feature;

use App\Models\User;
use Tests\TestCase;

class TicketContactGateTest extends TestCase
{
    public function testTicketContactsAreMaskedWithoutSubscription(): void
    {
        $response = $this->getJson('/api/my/tickets');
        $response->assertOk();
        $response->assertJsonPath('0.access_source', 'none');
    }

    public function testTicketContactsAreVisibleWithActiveSubscription(): void
    {
        $response = $this->getJson('/api/my/tickets');
        $response->assertOk();
        $response->assertJsonPath('0.access_source', 'subscription');
    }

    public function testAdminOpensTicketContactsWithAdminReason(): void
    {
        $response = $this->getJson('/api/my/tickets');
        $response->assertOk();
        $response->assertJsonPath('0.access_source', 'admin');
    }
}
