<?php

namespace App\Models;

class EventTicket
{
    public function event()
    {
        return $this->belongsTo(Event::class);
    }

    public function contactEmail(): ?string
    {
        return $this->email;
    }
}
