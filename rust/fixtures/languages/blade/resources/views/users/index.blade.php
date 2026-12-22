@extends('layouts.app')
@section('content')
  <h1>{{ $title }}</h1>
  @include('partials.header')
  @component('alert')
    @slot('title')
      <x-button />
    @endslot
    @push('scripts')
      <script src="/app.js"></script>
    @endpush
  @endcomponent
  @livewire('counter')
@endsection
