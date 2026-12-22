<template>
  <div>About</div>
</template>

<script setup lang="ts">
definePageMeta({ layout: 'admin', middleware: ['auth'] });
const auth = useAuth();
const date = formatDate();
</script>
