<?php

namespace App\Models\Support;

use App\Models\User\User;
use Illuminate\Database\Eloquent\Model;

class Ticket extends Model
{
    protected $table = 'tickets';

    protected $fillable = [
        'queue_id',
        'requester_id',
        'assignee_id',
        'subject',
        'status',
        'priority',
        'last_reply_at',
    ];

    public function queue()
    {
        return $this->belongsTo(Queue::class);
    }

    public function requester()
    {
        return $this->belongsTo(User::class, 'requester_id');
    }

    public function replies()
    {
        return $this->hasMany(TicketReply::class, 'ticket_id');
    }
}
