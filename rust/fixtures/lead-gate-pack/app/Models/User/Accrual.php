<?php

namespace App\Models\User;

use Illuminate\Database\Eloquent\Model;

class Accrual extends Model
{
    protected $fillable = ['user_id', 'amount', 'reason'];

    public function user()
    {
        return $this->belongsTo(User::class);
    }

    public function scopePositive($query)
    {
        return $query->where('amount', '>', 0);
    }
}
