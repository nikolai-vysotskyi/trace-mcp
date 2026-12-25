<?php

namespace App\Mail;

use App\Models\Events\EventLead;
use App\Models\Events\LeadMessage;
use Illuminate\Bus\Queueable;
use Illuminate\Mail\Mailable;
use Illuminate\Queue\SerializesModels;

class NewLeadMessageMail extends Mailable
{
    use Queueable, SerializesModels;

    public function __construct(
        public EventLead $lead,
        public LeadMessage $message,
    ) {
    }

    public function build(): self
    {
        return $this->subject('Новое сообщение по заявке')
            ->view('mail.new-message', [
                'lead' => $this->lead,
                'message' => $this->message,
            ]);
    }
}
