package com.example.demo;

@Service
public class OrderService {
  @Autowired
  private UserRepository userRepo;

  @Value("${orders.max}")
  private int maxOrders;

  public Order place(long userId) {
    User u = this.userRepo.findById(userId);
    if (!this.userRepo.isActive(u)) {
      throw new IllegalStateException("inactive");
    }
    return new Order(u);
  }
}
