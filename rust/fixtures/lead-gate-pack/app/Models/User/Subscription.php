<?php

namespace App\Models\User;

use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Model;

class Subscription extends Model
{
    use HasFactory;

    protected $fillable = [
        'user_id',
        'rate_plan_id',
        'payment_status',
        'end_date',
        'failed_payment_attempts',
    ];

    protected $casts = [
        'end_date' => 'datetime',
    ];

    public function user()
    {
        return $this->belongsTo(User::class);
    }

    public function ratePlan()
    {
        return $this->belongsTo(RatePlan::class);
    }

    public function hasReachedFailedPaymentLimit(): bool
    {
        return ($this->failed_payment_attempts ?? 0) >= 3;
    }

    public function isActive(): bool
    {
        return $this->payment_status === 'active' && $this->end_date?->isFuture() === true;
    }

    public function markFailedPayment(): void
    {
        $this->increment('failed_payment_attempts');
        $this->update(['payment_status' => 'failed']);
    }

    public function renew(?int $months = null): void
    {
        $months = $months ?? (int) ($this->ratePlan?->months ?? 1);
        $this->update([
            'payment_status' => 'active',
            'end_date' => now()->addMonths($months),
            'failed_payment_attempts' => 0,
        ]);
    }
}
