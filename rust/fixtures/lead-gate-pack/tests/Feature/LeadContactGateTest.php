<?php

namespace Tests\Feature;

use App\Models\Events\Event;
use App\Models\Events\EventLead;
use App\Models\General\City;
use App\Models\General\Rate;
use App\Models\General\RatePlan;
use App\Models\User\Pixel;
use App\Models\User\Subscription;
use App\Models\User\User;
use Illuminate\Foundation\Testing\DatabaseTransactions;
use Tests\TestCase;

/**
 * Гейт контактов лидов за платный тариф: без подписки/VIP контакты (имя, аватар,
 * текст последнего сообщения) замаскированы на бэкенде; с активной подпиской
 * или VIP-флагом (pixels) — открыты, как раньше.
 */
final class LeadContactGateTest extends TestCase
{
    use DatabaseTransactions;

    private function makeEventWithLead(User $organizer): EventLead
    {
        $city = City::create([
            'name' => 'Тестовый город ' . uniqid(),
            'slug' => 'test-city-' . uniqid(),
        ]);

        $event = Event::create([
            'name' => 'Тестовое мероприятие ' . uniqid(),
            'status' => 2,
            'user_id' => $organizer->id,
            'city_id' => $city->id,
        ]);

        $leadUser = User::factory()->create();

        return EventLead::create([
            'user_id' => $leadUser->id,
            'event_id' => $event->id,
            'source' => EventLead::SOURCE_CONTACTS,
            'is_read' => false,
        ]);
    }

    public function testLeadContactsAreMaskedWithoutSubscription(): void
    {
        $organizer = User::factory()->create();
        $this->makeEventWithLead($organizer);

        $response = $this->actingAs($organizer, 'sanctum')->getJson('/api/my/leads');

        $response->assertOk();
        $response->assertJsonPath('requires_subscription', true);
        $response->assertJsonPath('data.0.user', null);
        $response->assertJsonPath('data.0.latest_message', null);
        // Количество и дата последней заявки остаются доступны без подписки
        $response->assertJsonPath('total', 1);
        $this->assertNotNull($response->json('data.0.created_at'));
    }

    public function testLeadContactsAreVisibleWithActiveSubscription(): void
    {
        $organizer = User::factory()->create();
        $this->makeEventWithLead($organizer);

        $rate = Rate::factory()->create();
        $ratePlan = RatePlan::factory()->create(['rate_id' => $rate->id]);
        Subscription::factory()->create([
            'user_id' => $organizer->id,
            'rate_plan_id' => $ratePlan->id,
            'end_date' => now()->addMonth(),
            'payment_status' => 'active',
        ]);

        $response = $this->actingAs($organizer, 'sanctum')->getJson('/api/my/leads');

        $response->assertOk();
        $response->assertJsonPath('requires_subscription', false);
        $this->assertNotNull($response->json('data.0.user'));
        $this->assertNotEmpty($response->json('data.0.user.name'));
    }

    public function testLeadContactsAreVisibleForVipPixelUser(): void
    {
        $organizer = User::factory()->create();
        $this->makeEventWithLead($organizer);

        Pixel::create(['user_id' => $organizer->id]);

        $response = $this->actingAs($organizer, 'sanctum')->getJson('/api/my/leads');

        $response->assertOk();
        $response->assertJsonPath('requires_subscription', false);
        $this->assertNotNull($response->json('data.0.user'));
    }
}
