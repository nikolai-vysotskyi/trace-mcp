<?php

namespace Tests\Feature;

use App\Http\Controllers\Support\TicketController;
use App\Models\Support\Queue;
use App\Models\Support\Ticket;
use App\Models\User\Addon;
use App\Models\User\Plan;
use App\Models\User\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Tests\TestCase;

class TicketContactGateTest extends TestCase
{
    use RefreshDatabase;

    public function testContactsAreMaskedWithoutPlan(): void
    {
        $agent = User::factory()->create();
        $requester = User::factory()->create(['email' => 'requester@example.test', 'phone' => '+10000000042']);
        $queue = Queue::factory()->create(['owner_id' => $agent->id]);
        Ticket::factory()->create(['queue_id' => $queue->id, 'requester_id' => $requester->id]);

        $this->assertTrue(method_exists(TicketController::class, 'index'));
        $response = $this->actingAs($agent, 'sanctum')->getJson('/api/my/tickets');

        $response->assertOk();
        $response->assertJsonPath('requires_plan', true);
        $response->assertDontSee('requester@example.test');
        $response->assertDontSee('+10000000042');
    }

    public function testContactsAreVisibleWithActivePlan(): void
    {
        $agent = User::factory()->create();
        $requester = User::factory()->create(['email' => 'requester@example.test', 'phone' => '+10000000042']);
        $queue = Queue::factory()->create(['owner_id' => $agent->id]);
        Ticket::factory()->create(['queue_id' => $queue->id, 'requester_id' => $requester->id]);
        Plan::factory()->create(['user_id' => $agent->id, 'expires_at' => now()->addMonth()]);

        $this->assertTrue(method_exists(TicketController::class, 'index'));
        $response = $this->actingAs($agent, 'sanctum')->getJson('/api/my/tickets');

        $response->assertOk();
        $response->assertJsonPath('requires_plan', false);
        $response->assertSee('requester@example.test');
    }

    public function testContactsAreVisibleWithPriorityAddon(): void
    {
        $agent = User::factory()->create();
        $requester = User::factory()->create(['email' => 'requester@example.test', 'phone' => '+10000000042']);
        $queue = Queue::factory()->create(['owner_id' => $agent->id]);
        Ticket::factory()->create(['queue_id' => $queue->id, 'requester_id' => $requester->id]);
        Addon::factory()->create(['user_id' => $agent->id]);

        $this->assertTrue(method_exists(TicketController::class, 'index'));
        $response = $this->actingAs($agent, 'sanctum')->getJson('/api/my/tickets');

        $response->assertOk();
        $response->assertJsonPath('requires_plan', false);
        $response->assertSee('+10000000042');
    }
}
