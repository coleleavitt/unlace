// SPDX-License-Identifier: MIT
pragma solidity ^0.8.26;
contract Token {
    string public name = "Tok";
    mapping(address => uint256) public balanceOf;
    mapping(address => mapping(address => uint256)) public allowance;
    uint256 public totalSupply;
    address public owner;
    event Transfer(address indexed from, address indexed to, uint256 value);
    constructor() { owner = msg.sender; totalSupply = 1000; balanceOf[msg.sender] = 1000; }
    function transfer(address to, uint256 v) external returns (bool) { require(balanceOf[msg.sender] >= v); balanceOf[msg.sender] -= v; balanceOf[to] += v; emit Transfer(msg.sender, to, v); return true; }
    function approve(address s, uint256 v) external returns (bool) { allowance[msg.sender][s] = v; return true; }
    function mint(address to, uint256 v) external { require(msg.sender == owner); balanceOf[to] += v; totalSupply += v; }
    function setOwner(address o) external { require(msg.sender == owner); owner = o; }
    function sweep() external { require(msg.sender == owner); payable(owner).transfer(address(this).balance); }
}
