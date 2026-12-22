from django.views.generic import ListView, DetailView


class UserListView(ListView):
    model = User
    template_name = 'users/list.html'


class UserDetailView(DetailView):
    queryset = Profile.objects.all()
    template_name = 'users/detail.html'


class UserViewSet(ModelViewSet):
    serializer_class = UserSerializer
