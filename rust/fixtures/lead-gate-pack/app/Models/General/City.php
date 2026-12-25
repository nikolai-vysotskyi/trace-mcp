<?php

namespace App\Models\General;

use App\Models\Events\Event;
use Illuminate\Database\Eloquent\Model;

class City extends Model
{
    protected $fillable = ['name', 'slug', 'region_id', 'country_id', 'popular'];

    public function region()
    {
        return $this->belongsTo(Region::class);
    }

    public function country()
    {
        return $this->belongsTo(Country::class);
    }

    public function events()
    {
        return $this->hasMany(Event::class);
    }

    public function scopePopular($query)
    {
        return $query->where('popular', true);
    }

    public function publicUrl(): string
    {
        return '/' . $this->slug;
    }

    public function summary(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'slug' => $this->slug,
            'region' => $this->region?->name,
            'country' => $this->country?->name,
        ];
    }
}
