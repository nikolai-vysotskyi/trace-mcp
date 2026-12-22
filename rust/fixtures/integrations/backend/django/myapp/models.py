from django.db import models


class User(models.Model):
    name = models.CharField(max_length=100)
    email = models.EmailField(unique=True)
    role = models.ForeignKey('Role', on_delete=models.CASCADE, related_name='users')
    tags = models.ManyToManyField('Tag', blank=True)
    created_at = models.DateTimeField(db_index=True)

    class Meta:
        db_table = 'users'
        ordering = ['-created_at']


class Profile(models.Model):
    user = models.OneToOneField(User, on_delete=models.CASCADE)
    bio = models.TextField(blank=True)


class Role(models.Model):
    name = models.CharField(max_length=50, unique=True)


class Tag(models.Model):
    label = models.CharField(max_length=50)
