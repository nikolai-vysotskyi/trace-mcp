<?php

namespace App\Models\Events;

use App\Models\User\User;
use Illuminate\Database\Eloquent\Model;

class LeadMessage extends Model
{
    protected $fillable = [
        'event_lead_id',
        'sender_id',
        'message',
        'is_system',
        'is_read',
    ];

    protected $casts = [
        'is_system' => 'boolean',
        'is_read' => 'boolean',
    ];

    public function lead()
    {
        return $this->belongsTo(EventLead::class, 'event_lead_id');
    }

    public function sender()
    {
        return $this->belongsTo(User::class, 'sender_id');
    }

    public function scopeUnread($query)
    {
        return $query->where('is_read', false);
    }
}
