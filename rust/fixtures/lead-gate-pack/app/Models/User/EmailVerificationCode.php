<?php

namespace App\Models\User;

use Illuminate\Database\Eloquent\Model;

class EmailVerificationCode extends Model
{
    protected $fillable = ['user_id', 'code', 'expires_at'];

    protected $casts = ['expires_at' => 'datetime'];

    public static function issueFor(User $user): self
    {
        return self::create([
            'user_id' => $user->id,
            'code' => (string) random_int(100000, 999999),
            'expires_at' => now()->addMinutes(30),
        ]);
    }
}
