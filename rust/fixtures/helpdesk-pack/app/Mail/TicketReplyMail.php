<?php

namespace App\Mail;

use App\Models\Support\TicketReply;
use Illuminate\Mail\Mailable;

class TicketReplyMail extends Mailable
{
    public function __construct(public TicketReply $reply)
    {
    }
}
