<?php

namespace App\Models\General;

use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Model;

class RatePlan extends Model
{
    use HasFactory;

    protected $fillable = ['rate_id', 'name', 'price', 'months'];

    public function rate()
    {
        return $this->belongsTo(Rate::class);
    }

    public function scopeActive($query)
    {
        return $query->where('active', true);
    }
}
