<?php

namespace App\Models\Events;

use App\Models\User\User;
use Illuminate\Database\Eloquent\Model;

class ContentReport extends Model
{
    protected $fillable = ['event_id', 'user_id', 'reason', 'status'];

    public function event()
    {
        return $this->belongsTo(Event::class);
    }

    public function user()
    {
        return $this->belongsTo(User::class);
    }

    public function scopePending($query)
    {
        return $query->where('status', 'pending');
    }

    public function resolve(): void
    {
        $this->update(['status' => 'resolved']);
    }
}
