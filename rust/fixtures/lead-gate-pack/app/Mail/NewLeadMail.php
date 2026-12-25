<?php

namespace App\Mail;

use App\Models\Events\Event;
use App\Models\Events\EventLead;
use App\Models\User\User;
use Illuminate\Bus\Queueable;
use Illuminate\Mail\Mailable;
use Illuminate\Queue\SerializesModels;

class NewLeadMail extends Mailable
{
    use Queueable, SerializesModels;

    public function __construct(
        public Event $event,
        public EventLead $lead,
        public User $leadUser,
    ) {
    }

    public function build(): self
    {
        return $this->subject('Новая заявка на мероприятие ' . $this->event->name)
            ->view('mail.new-lead', [
                'event' => $this->event,
                'lead' => $this->lead,
                'leadUser' => $this->leadUser,
            ]);
    }
}
