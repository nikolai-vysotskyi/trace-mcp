package com.example.demo;

@Entity
public class Order {
  @ManyToOne
  private User user;

  @OneToMany(mappedBy = "order")
  private List<OrderItem> items;
}
