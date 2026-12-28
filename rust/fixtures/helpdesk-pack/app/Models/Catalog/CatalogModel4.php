<?php

namespace App\Models\Catalog;

use Illuminate\Database\Eloquent\Model;

class CatalogModel4 extends Model
{
    public function setField0Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_0'] = null;
            return;
        }
        $this->attributes['field_0'] = mb_substr($clean, 0, 80);
    }

    public function setField1Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_1'] = null;
            return;
        }
        $this->attributes['field_1'] = mb_substr($clean, 0, 81);
    }

    public function setField2Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_2'] = null;
            return;
        }
        $this->attributes['field_2'] = mb_substr($clean, 0, 82);
    }

    public function setField3Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_3'] = null;
            return;
        }
        $this->attributes['field_3'] = mb_substr($clean, 0, 83);
    }

    public function setField4Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_4'] = null;
            return;
        }
        $this->attributes['field_4'] = mb_substr($clean, 0, 84);
    }

    public function setField5Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_5'] = null;
            return;
        }
        $this->attributes['field_5'] = mb_substr($clean, 0, 85);
    }

    public function setField6Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_6'] = null;
            return;
        }
        $this->attributes['field_6'] = mb_substr($clean, 0, 86);
    }

    public function setField7Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_7'] = null;
            return;
        }
        $this->attributes['field_7'] = mb_substr($clean, 0, 87);
    }

    public function setField8Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_8'] = null;
            return;
        }
        $this->attributes['field_8'] = mb_substr($clean, 0, 88);
    }

    public function setField9Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['field_9'] = null;
            return;
        }
        $this->attributes['field_9'] = mb_substr($clean, 0, 89);
    }
}
