<?php

namespace App\Models\User;

use Illuminate\Foundation\Auth\User as Authenticatable;
use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Database\Eloquent\Relations\HasOne;

class User extends Authenticatable
{
    use HasFactory;

    protected $fillable = [
        'name',
        'email',
        'password',
        'display_name',
        'real_name',
        'avatar',
        'role',
        'city_id',
        'place_id',
    ];

    protected $hidden = [
        'password',
        'remember_token',
    ];

    protected $casts = [
        'email_verified_at' => 'datetime',
        'is_vip' => 'boolean',
    ];

    public function getUnsubscribeToken(): string
    {
        return hash_hmac('sha256', (string) $this->id, (string) config('app.key'));
    }

    public function getUnsubscribeUrl(string $type = 'all'): string
    {
        $token = $this->getUnsubscribeToken();

        return rtrim((string) config('app.url'), '/') . "/unsubscribe/{$this->id}/{$type}?token={$token}";
    }

    /**
     * Платный доступ: активная подписка на тариф или VIP-флаг (pixel).
     */
    public function computeIsPaid(): bool
    {
        $hasActiveSubscription = $this->subscriptions()
            ->where('end_date', '>', now())
            ->where('payment_status', 'active')
            ->exists();

        if ($hasActiveSubscription) {
            return true;
        }

        $pixels = $this->relationLoaded('pixels') ? $this->pixels_count : $this->pixels()->count();

        return ($pixels ?? 0) > 0;
    }

    public function computeSubscriptionData(): ?array
    {
        $subscription = $this->subscriptions()
            ->where('end_date', '>', now())
            ->orderByDesc('end_date')
            ->with('ratePlan.rate')
            ->first();

        if (!$subscription) {
            return null;
        }

        return [
            'id' => $subscription->id,
            'end_date' => $subscription->end_date,
            'payment_status' => $subscription->payment_status,
            'rate' => $subscription->ratePlan?->rate?->name,
            'price' => $subscription->ratePlan?->price,
        ];
    }

    public function scopeWithPaymentData($query)
    {
        return $query->with([
            'subscriptions' => function ($q) {
                $q->where('end_date', '>', now())->orderByDesc('end_date');
            },
        ]);
    }

    public function place()
    {
        return $this->belongsTo(Place::class);
    }

    public function city()
    {
        return $this->belongsTo(City::class);
    }

    public function additionalCity()
    {
        return $this->belongsTo(City::class, 'additional_city_id');
    }

    public function clients()
    {
        return $this->hasMany(Client::class, 'manager_id');
    }

    public function events(): HasMany
    {
        return $this->hasMany(Event::class);
    }

    public function channels(): HasMany
    {
        return $this->hasMany(Channel::class);
    }

    public function manager()
    {
        return $this->belongsTo(User::class, 'manager_id');
    }

    public function referrer()
    {
        return $this->belongsTo(User::class, 'referrer_id');
    }

    public function referrals(): HasMany
    {
        return $this->hasMany(User::class, 'referrer_id');
    }

    public function accruals(): HasMany
    {
        return $this->hasMany(Accrual::class);
    }

    public function withdrawals(): HasMany
    {
        return $this->hasMany(Withdrawal::class);
    }

    public function pixels(): HasMany
    {
        return $this->hasMany(Pixel::class);
    }

    public function managedChannels(): HasMany
    {
        return $this->hasMany(Channel::class, 'manager_id');
    }

    public function isAdmin(): bool
    {
        return $this->role === 'admin';
    }

    public function isAtLeastManager(): bool
    {
        return in_array($this->role, ['admin', 'manager'], true);
    }

    public function subscriptions(): HasMany
    {
        return $this->hasMany(Subscription::class);
    }

    public function paymentMethods(): HasMany
    {
        return $this->hasMany(UserPaymentMethod::class);
    }

    public function likedEvents()
    {
        return $this->belongsToMany(Event::class, 'event_likes');
    }

    public function leadsEvents(): HasMany
    {
        return $this->hasMany(EventLead::class);
    }

    public function getPaymentStatus(): string
    {
        if ($this->computeIsPaid()) {
            return 'paid';
        }

        $hasExpired = $this->subscriptions()
            ->where('end_date', '<=', now())
            ->exists();

        return $hasExpired ? 'expired' : 'free';
    }

    public function scopeWithPaymentStatus($query, $status)
    {
        if ($status === 'paid') {
            return $query->whereHas('subscriptions', function ($q) {
                $q->where('end_date', '>', now())->where('payment_status', 'active');
            })->orWhereHas('pixels');
        }

        if ($status === 'expired') {
            return $query->whereDoesntHave('subscriptions', function ($q) {
                $q->where('end_date', '>', now())->where('payment_status', 'active');
            })->whereHas('subscriptions', function ($q) {
                $q->where('end_date', '<=', now());
            });
        }

        return $query->whereDoesntHave('subscriptions', function ($q) {
            $q->where('end_date', '>', now())->where('payment_status', 'active');
        })->whereDoesntHave('pixels');
    }

    public function displayTitle(): string
    {
        if (!empty($this->display_name)) {
            return $this->display_name;
        }

        if (!empty($this->real_name)) {
            return $this->real_name;
        }

        return $this->name ?? 'Пользователь';
    }

    public function initials(): string
    {
        $parts = preg_split('/\s+/u', trim($this->displayTitle())) ?: [];
        $out = '';

        foreach (array_slice($parts, 0, 2) as $part) {
            $out .= mb_strtoupper(mb_substr($part, 0, 1));
        }

        return $out;
    }

    public function profileData(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'display_name' => $this->display_name,
            'real_name' => $this->real_name,
            'avatar' => $this->avatar,
            'role' => $this->role,
            'is_admin' => $this->isAdmin(),
            'is_paid' => $this->computeIsPaid(),
            'city_id' => $this->city_id,
        ];
    }
}
