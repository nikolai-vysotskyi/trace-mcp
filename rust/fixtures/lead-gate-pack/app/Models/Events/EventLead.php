<?php

namespace App\Models\Events;

use App\Models\User\User;
use Illuminate\Database\Eloquent\Model;

class EventLead extends Model
{
    public const SOURCE_CONTACTS = 'contacts';

    protected $fillable = [
        'user_id',
        'event_id',
        'source',
        'is_read',
    ];

    protected $casts = [
        'is_read' => 'boolean',
    ];

    public function user()
    {
        return $this->belongsTo(User::class);
    }

    public function event()
    {
        return $this->belongsTo(Event::class);
    }

    public function messages()
    {
        return $this->hasMany(LeadMessage::class);
    }

    public function latestMessage()
    {
        return $this->hasOne(LeadMessage::class)->latestOfMany();
    }

    public function unreadMessagesForOrganizer()
    {
        return $this->messages()->where('is_read', false);
    }

    public function markAsRead(): void
    {
        if (!$this->is_read) {
            $this->update(['is_read' => true]);
        }
    }

    public function getSourceLabelAttribute(): string
    {
        return match ($this->source) {
            self::SOURCE_CONTACTS => 'Контакты',
            'message' => 'Сообщение',
            default => 'Заявка',
        };
    }
}
