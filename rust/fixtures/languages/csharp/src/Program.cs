using System;
using System.Collections.Generic;
using static System.Math;
using Alias = System.Collections.Generic.List<string>;

namespace MyApp.Models
{
    [Serializable]
    public class User : BaseEntity, IComparable<User>
    {
        public string Name { get; set; }
        private const int MAX = 10;
        public static readonly string Tag = "user";
        public event EventHandler Changed;
        private int age;

        public User(string name)
        {
            Name = name;
        }

        public async Task<int> CountAsync()
        {
            return 1;
        }

        public class Nested
        {
            public void Go() {}
        }
    }

    public interface IService
    {
        void Start();
        string Name { get; }
        event EventHandler Changed;
    }

    public struct Point
    {
        public double X;
        public double Y;
    }

    public enum Color
    {
        Red,
        Green,
        Blue
    }

    public record Person(string Name, int Age);

    public delegate void Handler(string message);
}

namespace Outer.Inner
{
    public class Scoped
    {
        public void Run() {}
    }
}
