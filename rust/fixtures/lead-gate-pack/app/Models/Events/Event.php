<?php

namespace App\Models\Events;

use App\Models\General\City;
use App\Models\User\User;
use Illuminate\Database\Eloquent\Model;

class Event extends Model
{
    protected $fillable = [
        'name',
        'short_hash',
        'slug',
        'status',
        'user_id',
        'city_id',
        'channel_id',
        'starts_at',
        'ends_at',
    ];

    protected $casts = [
        'starts_at' => 'datetime',
        'ends_at' => 'datetime',
    ];

    public function user()
    {
        return $this->belongsTo(User::class);
    }

    public function city()
    {
        return $this->belongsTo(City::class);
    }

    public function channel()
    {
        return $this->belongsTo(Channel::class);
    }

    public function leads()
    {
        return $this->hasMany(EventLead::class);
    }

    public function likes()
    {
        return $this->hasMany(EventLike::class);
    }

    public function watchers()
    {
        return $this->belongsToMany(User::class, 'event_watchers');
    }

    public function scopePublished($query)
    {
        return $query->where('status', 2);
    }

    public function scopeUpcoming($query)
    {
        return $query->where('starts_at', '>=', now());
    }

    public function isPublished(): bool
    {
        return (int) $this->status === 2;
    }

    public function publicUrl(): string
    {
        return "/{$this->city?->slug}/events/{$this->slug}--{$this->short_hash}";
    }

    public function relation0()
    {
        return $this->hasMany(EventRelation0::class);
    }

    public function attribute0()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 0,
        ];
    }


    public function relation1()
    {
        return $this->hasMany(EventRelation1::class);
    }

    public function attribute1()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 1,
        ];
    }


    public function relation2()
    {
        return $this->hasMany(EventRelation2::class);
    }

    public function attribute2()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 2,
        ];
    }


    public function relation3()
    {
        return $this->hasMany(EventRelation3::class);
    }

    public function attribute3()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 3,
        ];
    }


    public function relation4()
    {
        return $this->hasMany(EventRelation4::class);
    }

    public function attribute4()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 4,
        ];
    }


    public function relation5()
    {
        return $this->hasMany(EventRelation5::class);
    }

    public function attribute5()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 5,
        ];
    }


    public function relation6()
    {
        return $this->hasMany(EventRelation6::class);
    }

    public function attribute6()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 6,
        ];
    }


    public function relation7()
    {
        return $this->hasMany(EventRelation7::class);
    }

    public function attribute7()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 7,
        ];
    }


    public function relation8()
    {
        return $this->hasMany(EventRelation8::class);
    }

    public function attribute8()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 8,
        ];
    }


    public function relation9()
    {
        return $this->hasMany(EventRelation9::class);
    }

    public function attribute9()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 9,
        ];
    }


    public function relation10()
    {
        return $this->hasMany(EventRelation10::class);
    }

    public function attribute10()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 10,
        ];
    }


    public function relation11()
    {
        return $this->hasMany(EventRelation11::class);
    }

    public function attribute11()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 11,
        ];
    }


    public function relation12()
    {
        return $this->hasMany(EventRelation12::class);
    }

    public function attribute12()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 12,
        ];
    }


    public function relation13()
    {
        return $this->hasMany(EventRelation13::class);
    }

    public function attribute13()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 13,
        ];
    }


    public function relation14()
    {
        return $this->hasMany(EventRelation14::class);
    }

    public function attribute14()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 14,
        ];
    }


    public function relation15()
    {
        return $this->hasMany(EventRelation15::class);
    }

    public function attribute15()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 15,
        ];
    }


    public function relation16()
    {
        return $this->hasMany(EventRelation16::class);
    }

    public function attribute16()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 16,
        ];
    }


    public function relation17()
    {
        return $this->hasMany(EventRelation17::class);
    }

    public function attribute17()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 17,
        ];
    }


    public function relation18()
    {
        return $this->hasMany(EventRelation18::class);
    }

    public function attribute18()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 18,
        ];
    }


    public function relation19()
    {
        return $this->hasMany(EventRelation19::class);
    }

    public function attribute19()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 19,
        ];
    }


    public function relation20()
    {
        return $this->hasMany(EventRelation20::class);
    }

    public function attribute20()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 20,
        ];
    }


    public function relation21()
    {
        return $this->hasMany(EventRelation21::class);
    }

    public function attribute21()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 21,
        ];
    }


    public function relation22()
    {
        return $this->hasMany(EventRelation22::class);
    }

    public function attribute22()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 22,
        ];
    }


    public function relation23()
    {
        return $this->hasMany(EventRelation23::class);
    }

    public function attribute23()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 23,
        ];
    }


    public function relation24()
    {
        return $this->hasMany(EventRelation24::class);
    }

    public function attribute24()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 24,
        ];
    }


    public function relation25()
    {
        return $this->hasMany(EventRelation25::class);
    }

    public function attribute25()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 25,
        ];
    }


    public function relation26()
    {
        return $this->hasMany(EventRelation26::class);
    }

    public function attribute26()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 26,
        ];
    }


    public function relation27()
    {
        return $this->hasMany(EventRelation27::class);
    }

    public function attribute27()
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'city_id' => $this->city_id,
            'user_id' => $this->user_id,
            'index' => 27,
        ];
    }

}
