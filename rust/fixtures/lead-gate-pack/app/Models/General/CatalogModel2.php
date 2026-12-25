<?php

namespace App\Models\General;

use Illuminate\Database\Eloquent\Model;

class CatalogModel2 extends Model
{
    protected $fillable = ['name', 'status', 'slug'];

    public function items()
    {
        return $this->hasMany(CatalogItem::class);
    }

    public function scopeActive($query)
    {
        return $query->where('status', 'active');
    }

    public function field2_0(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-0',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_1(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-1',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_2(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-2',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_3(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-3',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_4(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-4',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_5(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-5',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_6(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-6',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_7(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-7',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_8(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-8',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_9(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-9',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_10(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-10',
            'count' => $this->items()->count(),
        ];
    }


    public function field2_11(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '2-11',
            'count' => $this->items()->count(),
        ];
    }

}
