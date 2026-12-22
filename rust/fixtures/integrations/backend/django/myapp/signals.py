from django.db.models.signals import post_save
from django.dispatch import receiver


@receiver(post_save, sender=User)
def send_welcome_email(sender, instance, created, **kwargs):
    if created:
        send_email(instance.email)


@receiver([post_save, post_delete], sender='myapp.Profile')
def audit_profile(sender, instance, **kwargs):
    pass


post_save.connect(handle_role_change, sender=Role)
